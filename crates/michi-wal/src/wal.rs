use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex};

use crate::checksum::crc32c;
use crate::format::{decode, encode, Kind, HEADER_LEN};
use crate::sys::{RawFile, SysError};
use crate::varint::{decode_u64, encode_u64};

const WAL_FLAG_CHECKSUMMED: u16 = 0x0001;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalOp {
    Put { key: Vec<u8>, value: Vec<u8> },
    Delete { key: Vec<u8> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalRecord {
    pub lsn: u64,
    pub op: WalOp,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteBatch {
    ops: Vec<WalOp>,
}

impl WriteBatch {
    pub fn new() -> Self {
        Self { ops: Vec::new() }
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>) {
        self.ops.push(WalOp::Put { key, value });
    }

    pub fn delete(&mut self, key: Vec<u8>) {
        self.ops.push(WalOp::Delete { key });
    }

    pub fn len(&self) -> usize {
        self.ops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    pub fn ops(&self) -> &[WalOp] {
        &self.ops
    }

    pub fn into_ops(self) -> Vec<WalOp> {
        self.ops
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommitReceipt {
    pub first_lsn: u64,
    pub last_lsn: u64,
    pub records: usize,
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WalStats {
    pub fsyncs: u64,
    pub batches: u64,
    pub records: u64,
    pub bytes_written: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayMode {
    Strict,
    TruncateTail,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayReport {
    pub records: Vec<WalRecord>,
    pub valid_offset: u64,
    pub truncated_bytes: u64,
    pub max_lsn: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalError {
    Sys(SysError),
    Corrupted { offset: u64 },
    EmptyBatch,
}

pub fn encode_record(lsn: u64, op: &WalOp) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&encode_u64(lsn));
    let kind = match op {
        WalOp::Put { key, value } => {
            body.extend_from_slice(&encode_u64(key.len() as u64));
            body.extend_from_slice(&encode_u64(value.len() as u64));
            body.extend_from_slice(key);
            body.extend_from_slice(value);
            Kind::Put
        }
        WalOp::Delete { key } => {
            body.extend_from_slice(&encode_u64(key.len() as u64));
            body.extend_from_slice(key);
            Kind::Delete
        }
    };
    let checksum = crc32c(&body);
    body.extend_from_slice(&checksum.to_le_bytes());
    encode(kind, WAL_FLAG_CHECKSUMMED, &body)
}

pub fn decode_record(data: &[u8]) -> Option<(WalRecord, usize)> {
    let frame = decode(data).ok()?;
    if frame.flags != WAL_FLAG_CHECKSUMMED || frame.payload.len() < 4 {
        return None;
    }
    let body_len = frame.payload.len() - 4;
    let body = &frame.payload[..body_len];
    let mut crc_bytes = [0u8; 4];
    crc_bytes.copy_from_slice(&frame.payload[body_len..]);
    let expected_crc = u32::from_le_bytes(crc_bytes);
    if crc32c(body) != expected_crc {
        return None;
    }

    let (lsn, used_lsn) = decode_u64(body).ok()?;
    let rest = &body[used_lsn..];
    let op = match frame.kind {
        Kind::Put => {
            let (key_len, u1) = decode_u64(rest).ok()?;
            let (val_len, u2) = decode_u64(&rest[u1..]).ok()?;
            let start = u1 + u2;
            let key_len = key_len as usize;
            let val_len = val_len as usize;
            if start.checked_add(key_len)?.checked_add(val_len)? != rest.len() {
                return None;
            }
            let key = rest[start..start + key_len].to_vec();
            let value = rest[start + key_len..start + key_len + val_len].to_vec();
            WalOp::Put { key, value }
        }
        Kind::Delete => {
            let (key_len, u1) = decode_u64(rest).ok()?;
            let key_len = key_len as usize;
            if u1.checked_add(key_len)? != rest.len() {
                return None;
            }
            let key = rest[u1..u1 + key_len].to_vec();
            WalOp::Delete { key }
        }
        Kind::Header => return None,
    };

    Some((WalRecord { lsn, op }, HEADER_LEN + frame.payload.len()))
}

pub struct Wal {
    file: RawFile,
    next_lsn: u64,
    offset: u64,
    stats: WalStats,
}

impl Wal {
    pub fn open(path: &[u8], mode: ReplayMode) -> Result<(Wal, ReplayReport), WalError> {
        let file = RawFile::open_or_create(path).map_err(WalError::Sys)?;
        let file_len = file.len().map_err(WalError::Sys)?;

        let mut records = Vec::new();
        let mut valid_offset = 0u64;
        let mut max_lsn = 0u64;

        if file_len > 0 {
            let map = file.mmap_ro(file_len as usize).map_err(WalError::Sys)?;
            let slice = map.as_slice();
            let mut pos = 0usize;
            while pos < slice.len() {
                match decode_record(&slice[pos..]) {
                    Some((record, consumed)) => {
                        if record.lsn > max_lsn {
                            max_lsn = record.lsn;
                        }
                        records.push(record);
                        pos += consumed;
                        valid_offset = pos as u64;
                    }
                    None => match mode {
                        ReplayMode::Strict => {
                            return Err(WalError::Corrupted { offset: pos as u64 });
                        }
                        ReplayMode::TruncateTail => {
                            break;
                        }
                    },
                }
            }
        }

        let truncated_bytes = file_len.saturating_sub(valid_offset);
        if truncated_bytes > 0 {
            file.truncate(valid_offset).map_err(WalError::Sys)?;
            file.fsync().map_err(WalError::Sys)?;
        } else {
            file.seek_to(valid_offset).map_err(WalError::Sys)?;
        }

        let wal = Wal {
            file,
            next_lsn: max_lsn.saturating_add(1),
            offset: valid_offset,
            stats: WalStats::default(),
        };
        let report = ReplayReport {
            records,
            valid_offset,
            truncated_bytes,
            max_lsn,
        };
        Ok((wal, report))
    }

    pub fn append(&mut self, op: WalOp) -> Result<u64, WalError> {
        let mut batch = WriteBatch::new();
        batch.ops.push(op);
        let receipt = self.append_batch(&batch)?;
        Ok(receipt.last_lsn)
    }

    pub fn append_batch(&mut self, batch: &WriteBatch) -> Result<CommitReceipt, WalError> {
        if batch.is_empty() {
            return Err(WalError::EmptyBatch);
        }
        let first_lsn = self.next_lsn;
        let mut current_lsn = first_lsn;
        let mut buf = Vec::new();
        for op in &batch.ops {
            let encoded = encode_record(current_lsn, op);
            buf.extend_from_slice(&encoded);
            current_lsn += 1;
        }
        let last_lsn = current_lsn - 1;
        let written = self.file.write_all(&buf).map_err(WalError::Sys)?;
        self.file.fsync().map_err(WalError::Sys)?;

        self.next_lsn = current_lsn;
        self.offset += written as u64;
        self.stats.fsyncs += 1;
        self.stats.batches += 1;
        self.stats.records += batch.ops.len() as u64;
        self.stats.bytes_written += written as u64;

        Ok(CommitReceipt {
            first_lsn,
            last_lsn,
            records: batch.ops.len(),
            bytes: written,
        })
    }

    pub fn commit_group(&mut self, batches: &[WriteBatch]) -> Result<CommitReceipt, WalError> {
        let total_ops: usize = batches.iter().map(|b| b.len()).sum();
        if total_ops == 0 {
            return Err(WalError::EmptyBatch);
        }
        let first_lsn = self.next_lsn;
        let mut current_lsn = first_lsn;
        let mut buf = Vec::new();
        let mut non_empty_batches = 0u64;
        for batch in batches {
            if batch.is_empty() {
                continue;
            }
            non_empty_batches += 1;
            for op in &batch.ops {
                let encoded = encode_record(current_lsn, op);
                buf.extend_from_slice(&encoded);
                current_lsn += 1;
            }
        }
        let last_lsn = current_lsn - 1;
        let written = self.file.write_all(&buf).map_err(WalError::Sys)?;
        self.file.fsync().map_err(WalError::Sys)?;

        self.next_lsn = current_lsn;
        self.offset += written as u64;
        self.stats.fsyncs += 1;
        self.stats.batches += non_empty_batches;
        self.stats.records += total_ops as u64;
        self.stats.bytes_written += written as u64;

        Ok(CommitReceipt {
            first_lsn,
            last_lsn,
            records: total_ops,
            bytes: written,
        })
    }

    fn commit_submissions(
        &mut self,
        submissions: &[Submission],
    ) -> Result<Vec<(u64, CommitReceipt)>, WalError> {
        let mut buf = Vec::new();
        let mut receipts = Vec::with_capacity(submissions.len());
        let mut current_lsn = self.next_lsn;
        let mut total_records = 0u64;

        for submission in submissions {
            let first_lsn = current_lsn;
            let start_len = buf.len();
            for op in &submission.batch.ops {
                let encoded = encode_record(current_lsn, op);
                buf.extend_from_slice(&encoded);
                current_lsn += 1;
            }
            let last_lsn = current_lsn - 1;
            let sub_bytes = buf.len() - start_len;
            total_records += submission.batch.ops.len() as u64;
            receipts.push((
                submission.id,
                CommitReceipt {
                    first_lsn,
                    last_lsn,
                    records: submission.batch.ops.len(),
                    bytes: sub_bytes,
                },
            ));
        }

        let written = self.file.write_all(&buf).map_err(WalError::Sys)?;
        self.file.fsync().map_err(WalError::Sys)?;

        self.next_lsn = current_lsn;
        self.offset += written as u64;
        self.stats.fsyncs += 1;
        self.stats.batches += submissions.len() as u64;
        self.stats.records += total_records;
        self.stats.bytes_written += written as u64;

        Ok(receipts)
    }

    pub fn next_lsn(&self) -> u64 {
        self.next_lsn
    }

    pub fn ensure_min_next_lsn(&mut self, min_next: u64) {
        if self.next_lsn < min_next {
            self.next_lsn = min_next;
        }
    }

    pub fn reset(&mut self) -> Result<(), WalError> {
        self.file.truncate(0).map_err(WalError::Sys)?;
        self.file.fsync().map_err(WalError::Sys)?;
        self.offset = 0;
        self.stats.fsyncs += 1;
        Ok(())
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn stats(&self) -> WalStats {
        self.stats
    }
}

struct Submission {
    id: u64,
    batch: WriteBatch,
}

struct GroupState {
    wal: Option<Wal>,
    pending: Vec<Submission>,
    completed: BTreeMap<u64, Result<CommitReceipt, WalError>>,
    next_id: u64,
    leader_busy: bool,
}

pub struct GroupCommitWal {
    inner: Arc<(Mutex<GroupState>, Condvar)>,
}

impl Clone for GroupCommitWal {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl GroupCommitWal {
    pub fn new(wal: Wal) -> Self {
        let state = GroupState {
            wal: Some(wal),
            pending: Vec::new(),
            completed: BTreeMap::new(),
            next_id: 1,
            leader_busy: false,
        };
        Self {
            inner: Arc::new((Mutex::new(state), Condvar::new())),
        }
    }

    pub fn submit(&self, batch: WriteBatch) -> Result<CommitReceipt, WalError> {
        if batch.is_empty() {
            return Err(WalError::EmptyBatch);
        }
        let (lock, cvar) = &*self.inner;
        let mut guard = lock.lock().unwrap();
        let id = guard.next_id;
        guard.next_id += 1;
        guard.pending.push(Submission { id, batch });

        loop {
            if let Some(result) = guard.completed.remove(&id) {
                return result;
            }
            if !guard.leader_busy {
                guard.leader_busy = true;
                let mut wal = guard.wal.take().unwrap();
                let drained = std::mem::take(&mut guard.pending);
                drop(guard);

                let outcome = wal.commit_submissions(&drained);

                guard = lock.lock().unwrap();
                guard.wal = Some(wal);
                match outcome {
                    Ok(receipts) => {
                        for (sub_id, receipt) in receipts {
                            guard.completed.insert(sub_id, Ok(receipt));
                        }
                    }
                    Err(error) => {
                        for sub in drained {
                            guard.completed.insert(sub.id, Err(error));
                        }
                    }
                }
                guard.leader_busy = false;
                cvar.notify_all();
            } else {
                guard = cvar.wait(guard).unwrap();
            }
        }
    }

    pub fn stats(&self) -> WalStats {
        let (lock, cvar) = &*self.inner;
        let mut guard = lock.lock().unwrap();
        while guard.leader_busy {
            guard = cvar.wait(guard).unwrap();
        }
        guard.wal.as_ref().unwrap().stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    fn tmp_path(name: &str) -> Vec<u8> {
        format!("/tmp/michi-wal-test-{}-{}.wal", name, std::process::id()).into_bytes()
    }

    fn cleanup(path: &[u8]) {
        let _ = std::fs::remove_file(String::from_utf8_lossy(path).as_ref());
    }

    #[test]
    fn record_roundtrip_and_payload_corruption() {
        let put = encode_record(
            7,
            &WalOp::Put {
                key: b"alpha".to_vec(),
                value: b"beta".to_vec(),
            },
        );
        let (decoded, used) = decode_record(&put).unwrap();
        assert_eq!(used, put.len());
        assert_eq!(decoded.lsn, 7);
        assert_eq!(
            decoded.op,
            WalOp::Put {
                key: b"alpha".to_vec(),
                value: b"beta".to_vec(),
            }
        );

        let mut corrupted = put.clone();
        let last = corrupted.len() - 6;
        corrupted[last] ^= 0x01;
        assert!(decode_record(&corrupted).is_none());

        let del = encode_record(8, &WalOp::Delete { key: b"alpha".to_vec() });
        let (decoded_del, used_del) = decode_record(&del).unwrap();
        assert_eq!(used_del, del.len());
        assert_eq!(decoded_del.lsn, 8);
        assert_eq!(decoded_del.op, WalOp::Delete { key: b"alpha".to_vec() });
    }

    #[test]
    fn append_group_commit_and_replay() {
        let path = tmp_path("group");
        cleanup(&path);

        {
            let (mut wal, report) = Wal::open(&path, ReplayMode::Strict).unwrap();
            assert!(report.records.is_empty());
            assert_eq!(wal.next_lsn(), 1);

            let lsn1 = wal
                .append(WalOp::Put {
                    key: b"k1".to_vec(),
                    value: b"v1".to_vec(),
                })
                .unwrap();
            assert_eq!(lsn1, 1);

            let mut b1 = WriteBatch::new();
            b1.put(b"k2".to_vec(), b"v2".to_vec());
            b1.put(b"k3".to_vec(), b"v3".to_vec());

            let mut b2 = WriteBatch::new();
            b2.delete(b"k1".to_vec());
            b2.put(b"k4".to_vec(), b"v4".to_vec());

            let receipt = wal.commit_group(&[b1, b2]).unwrap();
            assert_eq!(receipt.first_lsn, 2);
            assert_eq!(receipt.last_lsn, 5);
            assert_eq!(receipt.records, 4);

            let stats = wal.stats();
            assert_eq!(stats.fsyncs, 2);
            assert_eq!(stats.batches, 3);
            assert_eq!(stats.records, 5);
        }

        {
            let (mut wal, report) = Wal::open(&path, ReplayMode::Strict).unwrap();
            assert_eq!(report.records.len(), 5);
            assert_eq!(report.max_lsn, 5);
            assert_eq!(report.truncated_bytes, 0);
            assert_eq!(wal.next_lsn(), 6);

            let lsn6 = wal
                .append(WalOp::Put {
                    key: b"k5".to_vec(),
                    value: b"v5".to_vec(),
                })
                .unwrap();
            assert_eq!(lsn6, 6);
        }

        let (_wal, report) = Wal::open(&path, ReplayMode::Strict).unwrap();
        assert_eq!(report.records.len(), 6);
        assert_eq!(report.max_lsn, 6);

        cleanup(&path);
    }

    #[test]
    fn torn_tail_is_rejected_in_strict_mode_and_truncated_in_recovery_mode() {
        let path = tmp_path("torn");
        cleanup(&path);

        {
            let (mut wal, _) = Wal::open(&path, ReplayMode::Strict).unwrap();
            wal.append(WalOp::Put {
                key: b"good".to_vec(),
                value: b"data".to_vec(),
            })
            .unwrap();
            let partial = encode_record(
                2,
                &WalOp::Put {
                    key: b"half".to_vec(),
                    value: b"written".to_vec(),
                },
            );
            let raw = RawFile::open(&path).unwrap();
            raw.seek_end().unwrap();
            raw.write_all(&partial[..partial.len() - 5]).unwrap();
            raw.fsync().unwrap();
        }

        assert!(matches!(
            Wal::open(&path, ReplayMode::Strict),
            Err(WalError::Corrupted { .. })
        ));

        {
            let (mut wal, report) = Wal::open(&path, ReplayMode::TruncateTail).unwrap();
            assert_eq!(report.records.len(), 1);
            assert_eq!(report.max_lsn, 1);
            assert!(report.truncated_bytes > 0);
            let lsn2 = wal
                .append(WalOp::Put {
                    key: b"after".to_vec(),
                    value: b"recovery".to_vec(),
                })
                .unwrap();
            assert_eq!(lsn2, 2);
        }

        let (_wal, report) = Wal::open(&path, ReplayMode::Strict).unwrap();
        assert_eq!(report.records.len(), 2);
        assert_eq!(report.max_lsn, 2);
        cleanup(&path);
    }

    #[test]
    fn concurrent_group_commit_coalesces_and_recovers_all_writes() {
        let path = tmp_path("concurrent");
        cleanup(&path);

        let (wal, _) = Wal::open(&path, ReplayMode::Strict).unwrap();
        let gc = GroupCommitWal::new(wal);

        let mut handles = Vec::new();
        for tid in 0..6u64 {
            let gc_clone = gc.clone();
            handles.push(thread::spawn(move || {
                for i in 0..10u64 {
                    let mut batch = WriteBatch::new();
                    batch.put(
                        format!("t{}-k{}", tid, i).into_bytes(),
                        format!("v{}-{}", tid, i).into_bytes(),
                    );
                    let receipt = gc_clone.submit(batch).unwrap();
                    assert_eq!(receipt.records, 1);
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }

        let stats = gc.stats();
        assert_eq!(stats.records, 60);
        assert_eq!(stats.batches, 60);
        assert!(stats.fsyncs >= 1 && stats.fsyncs <= 60);
        drop(gc);

        let (_wal, report) = Wal::open(&path, ReplayMode::Strict).unwrap();
        assert_eq!(report.records.len(), 60);
        assert_eq!(report.max_lsn, 60);

        cleanup(&path);
    }
}
