use std::collections::BTreeMap;

use michi_rng::Pcg32;
use michi_wal::{
    encode_record, CommitReceipt, RawFile, ReplayMode, Wal, WalError, WalOp, WalStats, WriteBatch,
};

use crate::memtable::{MemLookup, MemTable};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineError {
    Wal(WalError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryReport {
    pub records_replayed: usize,
    pub max_lsn: u64,
    pub live_keys: usize,
    pub truncated_bytes: u64,
}

pub struct Engine {
    wal: Wal,
    memtable: MemTable,
}

impl Engine {
    pub fn open(path: &[u8], seed: u64) -> Result<(Engine, RecoveryReport), EngineError> {
        Self::open_with_mode(path, seed, ReplayMode::TruncateTail)
    }

    pub fn open_strict(path: &[u8], seed: u64) -> Result<(Engine, RecoveryReport), EngineError> {
        Self::open_with_mode(path, seed, ReplayMode::Strict)
    }

    fn open_with_mode(
        path: &[u8],
        seed: u64,
        mode: ReplayMode,
    ) -> Result<(Engine, RecoveryReport), EngineError> {
        let (wal, replay) = Wal::open(path, mode).map_err(EngineError::Wal)?;
        let mut memtable = MemTable::new(seed);
        let records_replayed = replay.records.len();
        for record in replay.records {
            match record.op {
                WalOp::Put { key, value } => memtable.put(key, value, record.lsn),
                WalOp::Delete { key } => memtable.delete(key, record.lsn),
            }
        }
        let report = RecoveryReport {
            records_replayed,
            max_lsn: replay.max_lsn,
            live_keys: memtable.live_key_count(),
            truncated_bytes: replay.truncated_bytes,
        };
        Ok((Engine { wal, memtable }, report))
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> Result<u64, EngineError> {
        let lsn = self
            .wal
            .append(WalOp::Put {
                key: key.clone(),
                value: value.clone(),
            })
            .map_err(EngineError::Wal)?;
        self.memtable.put(key, value, lsn);
        Ok(lsn)
    }

    pub fn delete(&mut self, key: Vec<u8>) -> Result<u64, EngineError> {
        let lsn = self
            .wal
            .append(WalOp::Delete { key: key.clone() })
            .map_err(EngineError::Wal)?;
        self.memtable.delete(key, lsn);
        Ok(lsn)
    }

    pub fn apply_batch(&mut self, batch: WriteBatch) -> Result<CommitReceipt, EngineError> {
        let receipt = self.wal.append_batch(&batch).map_err(EngineError::Wal)?;
        self.apply_ops_to_memtable(receipt.first_lsn, batch.into_ops());
        Ok(receipt)
    }

    pub fn apply_group(&mut self, batches: Vec<WriteBatch>) -> Result<CommitReceipt, EngineError> {
        let receipt = self.wal.commit_group(&batches).map_err(EngineError::Wal)?;
        let mut lsn = receipt.first_lsn;
        for batch in batches {
            let count = batch.len() as u64;
            self.apply_ops_to_memtable(lsn, batch.into_ops());
            lsn += count;
        }
        Ok(receipt)
    }

    fn apply_ops_to_memtable(&mut self, first_lsn: u64, ops: Vec<WalOp>) {
        let mut lsn = first_lsn;
        for op in ops {
            match op {
                WalOp::Put { key, value } => self.memtable.put(key, value, lsn),
                WalOp::Delete { key } => self.memtable.delete(key, lsn),
            }
            lsn += 1;
        }
    }

    pub fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        match self.memtable.get(key) {
            MemLookup::Found(value) => Some(value),
            MemLookup::Deleted | MemLookup::Missing => None,
        }
    }

    pub fn get_at(&self, key: &[u8], snapshot_lsn: u64) -> Option<Vec<u8>> {
        match self.memtable.get_at(key, snapshot_lsn) {
            MemLookup::Found(value) => Some(value),
            MemLookup::Deleted | MemLookup::Missing => None,
        }
    }

    pub fn scan(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.memtable.live_entries()
    }

    pub fn range(&self, start: &[u8], end: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.memtable.range_live(start, end)
    }

    pub fn wal_stats(&self) -> WalStats {
        self.wal.stats()
    }

    pub fn memtable_bytes(&self) -> usize {
        self.memtable.approx_bytes()
    }

    pub fn last_lsn(&self) -> u64 {
        self.memtable.max_lsn()
    }
}

pub struct StorageSelftestReport {
    pub seed: u64,
    pub ops: usize,
    pub batches: u64,
    pub fsyncs: u64,
    pub replayed: usize,
    pub live_keys: usize,
    pub torn_truncated: u64,
    pub second_replay_records: usize,
    pub verified: bool,
}

impl StorageSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.verified
            && self.replayed == self.ops
            && self.torn_truncated > 0
            && self.fsyncs < self.ops as u64
            && self.second_replay_records == self.ops + 1
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} ops={} batches={} fsyncs={} replayed={} live_keys={} torn_truncated={} second_replay={} verified={}\n",
            self.seed,
            self.ops,
            self.batches,
            self.fsyncs,
            self.replayed,
            self.live_keys,
            self.torn_truncated,
            self.second_replay_records,
            self.verified
        )
    }
}

pub fn selftest_replay(
    path: &[u8],
    seed: u64,
    ops: usize,
) -> Result<StorageSelftestReport, EngineError> {
    let _ = std::fs::remove_file(String::from_utf8_lossy(path).as_ref());
    let mut rng = Pcg32::new(seed, 0x5354_4f52_4147_4553);
    let mut reference: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut touched: Vec<Vec<u8>> = Vec::new();
    let (batches_committed, fsyncs_done);

    {
        let (mut engine, initial) = Engine::open(path, seed)?;
        assert_eq!(initial.records_replayed, 0);

        let mut remaining = ops;
        while remaining > 0 {
            if remaining >= 4 && rng.below(3) != 0 {
                let mut g1 = WriteBatch::new();
                let mut g2 = WriteBatch::new();
                for slot in 0..4 {
                    let key = format!("k{:03}", rng.below(64)).into_bytes();
                    touched.push(key.clone());
                    if rng.below(4) == 0 {
                        reference.remove(&key);
                        if slot < 2 {
                            g1.delete(key);
                        } else {
                            g2.delete(key);
                        }
                    } else {
                        let val = format!("v{}", rng.next_u64()).into_bytes();
                        reference.insert(key.clone(), val.clone());
                        if slot < 2 {
                            g1.put(key, val);
                        } else {
                            g2.put(key, val);
                        }
                    }
                }
                engine.apply_group(vec![g1, g2])?;
                remaining -= 4;
            } else {
                let key = format!("k{:03}", rng.below(64)).into_bytes();
                touched.push(key.clone());
                if rng.below(4) == 0 {
                    reference.remove(&key);
                    engine.delete(key)?;
                } else {
                    let val = format!("v{}", rng.next_u64()).into_bytes();
                    reference.insert(key.clone(), val.clone());
                    engine.put(key, val)?;
                }
                remaining -= 1;
            }
        }

        let stats = engine.wal_stats();
        batches_committed = stats.batches;
        fsyncs_done = stats.fsyncs;

        let torn = encode_record(
            engine.last_lsn() + 1,
            &WalOp::Put {
                key: b"torn-key".to_vec(),
                value: b"uncommitted-tail".to_vec(),
            },
        );
        let raw = RawFile::open(path).map_err(|e| EngineError::Wal(WalError::Sys(e)))?;
        raw.seek_end()
            .map_err(|e| EngineError::Wal(WalError::Sys(e)))?;
        raw.write_all(&torn[..torn.len() - 7])
            .map_err(|e| EngineError::Wal(WalError::Sys(e)))?;
        raw.fsync()
            .map_err(|e| EngineError::Wal(WalError::Sys(e)))?;
    }

    let (replayed, live_keys, torn_truncated, verified);
    {
        let (mut engine, report) = Engine::open(path, seed)?;
        replayed = report.records_replayed;
        live_keys = report.live_keys;
        torn_truncated = report.truncated_bytes;

        let expected_scan: Vec<(Vec<u8>, Vec<u8>)> =
            reference.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let mut all_ok = engine.scan() == expected_scan && engine.get(b"torn-key").is_none();
        for key in &touched {
            if engine.get(key) != reference.get(key).cloned() {
                all_ok = false;
            }
        }
        verified = all_ok;

        let next = engine.put(b"post-recovery".to_vec(), b"ok".to_vec())?;
        assert_eq!(next, report.max_lsn + 1);
    }

    let second_replay_records = {
        let (engine, report) = Engine::open_strict(path, seed)?;
        assert_eq!(engine.get(b"post-recovery"), Some(b"ok".to_vec()));
        report.records_replayed
    };

    let _ = std::fs::remove_file(String::from_utf8_lossy(path).as_ref());

    Ok(StorageSelftestReport {
        seed,
        ops,
        batches: batches_committed,
        fsyncs: fsyncs_done,
        replayed,
        live_keys,
        torn_truncated,
        second_replay_records,
        verified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_path(name: &str) -> Vec<u8> {
        format!("/tmp/michi-storage-test-{}-{}.wal", name, std::process::id()).into_bytes()
    }

    #[test]
    fn engine_put_delete_group_commit_and_restart_replay() {
        let path = tmp_path("replay");
        let _ = std::fs::remove_file(String::from_utf8_lossy(&path).as_ref());

        {
            let (mut engine, report) = Engine::open(&path, 42).unwrap();
            assert_eq!(report.records_replayed, 0);
            engine.put(b"a".to_vec(), b"1".to_vec()).unwrap();
            engine.put(b"b".to_vec(), b"2".to_vec()).unwrap();

            let mut b1 = WriteBatch::new();
            b1.put(b"a".to_vec(), b"10".to_vec());
            b1.put(b"c".to_vec(), b"3".to_vec());

            let mut b2 = WriteBatch::new();
            b2.delete(b"b".to_vec());

            let receipt = engine.apply_group(vec![b1, b2]).unwrap();
            assert_eq!(receipt.first_lsn, 3);
            assert_eq!(receipt.last_lsn, 5);
            assert_eq!(engine.wal_stats().fsyncs, 3);
            assert_eq!(engine.get(b"a"), Some(b"10".to_vec()));
            assert_eq!(engine.get(b"b"), None);
            assert_eq!(engine.get_at(b"a", 1), Some(b"1".to_vec()));
        }

        {
            let (engine, report) = Engine::open_strict(&path, 42).unwrap();
            assert_eq!(report.records_replayed, 5);
            assert_eq!(report.max_lsn, 5);
            assert_eq!(report.live_keys, 2);
            assert_eq!(engine.get(b"a"), Some(b"10".to_vec()));
            assert_eq!(engine.get(b"b"), None);
            assert_eq!(engine.get(b"c"), Some(b"3".to_vec()));
            assert_eq!(engine.get_at(b"b", 2), Some(b"2".to_vec()));
        }

        let _ = std::fs::remove_file(String::from_utf8_lossy(&path).as_ref());
    }

    #[test]
    fn selftest_replay_passes_with_torn_tail_recovery() {
        let path = tmp_path("selftest");
        let report = selftest_replay(&path, 42, 200).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
