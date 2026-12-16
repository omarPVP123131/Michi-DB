use std::collections::BTreeMap;
use std::path::PathBuf;

use michi_rng::Pcg32;
use michi_wal::WalOp;

use crate::backup::{
    restore_snapshot, take_incremental_snapshot, ChunkStore, PitrManager,
};
use crate::crypto_rest::{hex_digest, sha256, RestKeyRing};
use crate::lsm::{Lsm, LsmConfig};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScrubReport {
    pub chunks_checked: usize,
    pub chunks_ok: usize,
    pub corrupted: Vec<[u8; 32]>,
}

impl ScrubReport {
    pub fn is_clean(&self) -> bool {
        self.corrupted.is_empty() && self.chunks_ok == self.chunks_checked
    }
}

pub struct Scrubber;

impl Scrubber {
    pub fn scrub(store: &ChunkStore) -> ScrubReport {
        let digests = store.all_digests();
        let mut chunks_ok = 0usize;
        let mut corrupted = Vec::new();
        for d in &digests {
            match store.get_chunk(d) {
                Ok(_) => chunks_ok += 1,
                Err(_) => corrupted.push(*d),
            }
        }
        ScrubReport {
            chunks_checked: digests.len(),
            chunks_ok,
            corrupted,
        }
    }

    pub fn inject_bit_flip(
        store: &ChunkStore,
        digest: &[u8; 32],
        byte_offset: usize,
    ) -> Result<(), &'static str> {
        let path = store.chunk_path(digest);
        let mut raw = std::fs::read(&path).map_err(|_| "missing chunk for bit-flip")?;
        if raw.is_empty() {
            return Err("empty chunk file");
        }
        let idx = byte_offset % raw.len();
        raw[idx] ^= 0x40;
        std::fs::write(&path, &raw).map_err(|_| "failed to write bit-flipped chunk")?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChainError {
    InvalidGenesis,
    SequenceGap { expected: u64, found: u64 },
    BrokenLink { seq: u64 },
    HashMismatch { seq: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainEntry {
    pub seq: u64,
    pub lsn: u64,
    pub prev_hash: [u8; 32],
    pub payload_hash: [u8; 32],
    pub entry_hash: [u8; 32],
    pub action: String,
}

impl ChainEntry {
    pub fn compute_hash(
        prev_hash: &[u8; 32],
        seq: u64,
        lsn: u64,
        payload_hash: &[u8; 32],
        action: &str,
    ) -> [u8; 32] {
        let mut buf = Vec::with_capacity(80 + action.len());
        buf.extend_from_slice(prev_hash);
        buf.extend_from_slice(&seq.to_le_bytes());
        buf.extend_from_slice(&lsn.to_le_bytes());
        buf.extend_from_slice(payload_hash);
        buf.extend_from_slice(action.as_bytes());
        sha256(&buf)
    }
}

#[derive(Clone, Debug, Default)]
pub struct TamperEvidentChain {
    entries: Vec<ChainEntry>,
}

impl TamperEvidentChain {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn head_hash(&self) -> [u8; 32] {
        self.entries
            .last()
            .map(|e| e.entry_hash)
            .unwrap_or([0u8; 32])
    }

    pub fn append(&mut self, lsn: u64, action: &str, payload: &[u8]) -> [u8; 32] {
        let seq = self.entries.len() as u64;
        let prev_hash = self.head_hash();
        let payload_hash = sha256(payload);
        let entry_hash = ChainEntry::compute_hash(&prev_hash, seq, lsn, &payload_hash, action);
        self.entries.push(ChainEntry {
            seq,
            lsn,
            prev_hash,
            payload_hash,
            entry_hash,
            action: action.to_string(),
        });
        entry_hash
    }

    pub fn verify(&self) -> Result<[u8; 32], ChainError> {
        let mut expected_prev = [0u8; 32];
        for (idx, entry) in self.entries.iter().enumerate() {
            if idx == 0 && entry.prev_hash != [0u8; 32] {
                return Err(ChainError::InvalidGenesis);
            }
            if entry.seq != idx as u64 {
                return Err(ChainError::SequenceGap {
                    expected: idx as u64,
                    found: entry.seq,
                });
            }
            if entry.prev_hash != expected_prev {
                return Err(ChainError::BrokenLink { seq: entry.seq });
            }
            let recomputed = ChainEntry::compute_hash(
                &entry.prev_hash,
                entry.seq,
                entry.lsn,
                &entry.payload_hash,
                &entry.action,
            );
            if recomputed != entry.entry_hash {
                return Err(ChainError::HashMismatch { seq: entry.seq });
            }
            expected_prev = entry.entry_hash;
        }
        Ok(expected_prev)
    }

    pub fn entries_mut(&mut self) -> &mut Vec<ChainEntry> {
        &mut self.entries
    }
}

pub struct SecurityReport {
    pub seed: u64,
    pub sha256_nist_ok: bool,
    pub active_key_id: u32,
    pub rekeyed_chunks: usize,
    pub snapshots: usize,
    pub unique_chunks: usize,
    pub dedup_ratio: f64,
    pub pitr_exact: usize,
    pub pitr_total: usize,
    pub scrub_clean_checked: usize,
    pub bitrot_detected: usize,
    pub bitrot_injected: usize,
    pub chain_entries: usize,
    pub chain_head_prefix: String,
    pub tamper_detected: usize,
    pub tamper_tests: usize,
}

impl SecurityReport {
    pub fn is_ok(&self) -> bool {
        self.sha256_nist_ok
            && self.active_key_id == 2
            && self.rekeyed_chunks > 0
            && self.snapshots == 3
            && self.dedup_ratio > 2.0
            && self.pitr_exact == self.pitr_total
            && self.pitr_total == 5
            && self.scrub_clean_checked == self.unique_chunks
            && self.bitrot_detected == self.bitrot_injected
            && self.bitrot_injected == 3
            && self.tamper_detected == self.tamper_tests
            && self.tamper_tests == 3
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} sha256_nist={} key_id={} rekeyed={} snaps={} chunks={} dedup_ratio={:.2}x pitr={}/{} scrub_checked={} bitrot_detected={}/{} chain_len={} head={} tamper_detected={}/{}\n",
            self.seed,
            self.sha256_nist_ok,
            self.active_key_id,
            self.rekeyed_chunks,
            self.snapshots,
            self.unique_chunks,
            self.dedup_ratio,
            self.pitr_exact,
            self.pitr_total,
            self.scrub_clean_checked,
            self.bitrot_detected,
            self.bitrot_injected,
            self.chain_entries,
            self.chain_head_prefix,
            self.tamper_detected,
            self.tamper_tests
        )
    }
}

pub fn selftest_security(seed: u64) -> Result<SecurityReport, &'static str> {
    let sha256_nist_ok = hex_digest(&sha256(b"abc"))
        == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    let mut rng = Pcg32::new(seed, 7);
    let mut base_dir: PathBuf = std::env::temp_dir();
    base_dir.push(format!("michi-security-selftest-{}-{}", std::process::id(), seed));
    let _ = std::fs::remove_dir_all(&base_dir);
    let lsm_dir = base_dir.join("lsm");
    let backup_dir = base_dir.join("backup");

    let cfg = LsmConfig {
        memtable_flush_bytes: 16 * 1024,
        seed,
        ..LsmConfig::default()
    };
    let mut lsm = Lsm::open(&lsm_dir, cfg).map_err(|_| "failed to open lsm for security test")?;

    let kek = sha256(format!("michi-kek-{}", seed).as_bytes());
    let dek1 = sha256(format!("michi-dek1-{}", seed).as_bytes());
    let dek2 = sha256(format!("michi-dek2-{}", seed).as_bytes());
    let ring = RestKeyRing::new(kek, dek1);
    let mut store = ChunkStore::open(&backup_dir, ring)?;
    let mut pitr = PitrManager::new();
    let mut chain = TamperEvidentChain::new();

    let mut checkpoints: Vec<(u64, BTreeMap<Vec<u8>, Vec<u8>>)> = Vec::new();
    let mut last_lsn = 0u64;

    for i in 0..384u32 {
        let key = format!("acct:{:04}", i).into_bytes();
        let val = format!(
            "balance={};region=us-east;seed={};pad=0123456789abcdef",
            (rng.next_u32() % 10_000),
            seed
        )
        .into_bytes();
        last_lsn = lsm
            .put(key.clone(), val.clone())
            .map_err(|_| "lsm put failed")?;
        pitr.record_wal(
            last_lsn,
            WalOp::Put {
                key: key.clone(),
                value: val.clone(),
            },
        );
        if i % 64 == 0 {
            chain.append(last_lsn, "PUT_BATCH", &val);
        }
        if i == 120 {
            let snap_map: BTreeMap<Vec<u8>, Vec<u8>> =
                lsm.scan().map_err(|_| "lsm scan failed")?.into_iter().collect();
            checkpoints.push((last_lsn, snap_map));
        }
    }

    let state1: BTreeMap<Vec<u8>, Vec<u8>> =
        lsm.scan().map_err(|_| "lsm scan s1 failed")?.into_iter().collect();
    let s1 = take_incremental_snapshot(&mut store, 1, None, last_lsn, &state1)?;
    pitr.record_snapshot(s1.clone());
    chain.append(last_lsn, "SNAPSHOT_1", &s1.state_hash);
    checkpoints.push((last_lsn, state1));

    for i in 0..16u32 {
        let key = format!("acct:{:04}", i).into_bytes();
        let val = format!("balance={};updated=v2;pad=0123456789abcdef", 9000 + i).into_bytes();
        last_lsn = lsm
            .put(key.clone(), val.clone())
            .map_err(|_| "lsm put v2 failed")?;
        pitr.record_wal(last_lsn, WalOp::Put { key, value: val });
        if i == 7 {
            let mid: BTreeMap<Vec<u8>, Vec<u8>> =
                lsm.scan().map_err(|_| "lsm scan mid failed")?.into_iter().collect();
            checkpoints.push((last_lsn, mid));
        }
    }

    let state2: BTreeMap<Vec<u8>, Vec<u8>> =
        lsm.scan().map_err(|_| "lsm scan s2 failed")?.into_iter().collect();
    let s2 = take_incremental_snapshot(&mut store, 2, Some(1), last_lsn, &state2)?;
    pitr.record_snapshot(s2.clone());
    chain.append(last_lsn, "SNAPSHOT_2", &s2.state_hash);
    checkpoints.push((last_lsn, state2));

    let active_key_id = store.keyring_mut().rotate(dek2);
    let rekeyed_chunks = store.rekey_all()?;
    chain.append(last_lsn, "KEY_ROTATE_REKEY", &active_key_id.to_le_bytes());

    for i in 16..24u32 {
        let key = format!("acct:{:04}", i).into_bytes();
        last_lsn = lsm
            .delete(key.clone())
            .map_err(|_| "lsm delete failed")?;
        pitr.record_wal(last_lsn, WalOp::Delete { key });
    }

    let state3: BTreeMap<Vec<u8>, Vec<u8>> =
        lsm.scan().map_err(|_| "lsm scan s3 failed")?.into_iter().collect();
    let s3 = take_incremental_snapshot(&mut store, 3, Some(2), last_lsn, &state3)?;
    if restore_snapshot(&store, &s3)? != state3 {
        return Err("snapshot 3 restore mismatch");
    }
    pitr.record_snapshot(s3.clone());
    chain.append(last_lsn, "SNAPSHOT_3", &s3.state_hash);
    checkpoints.push((last_lsn, state3));

    let mut pitr_exact = 0usize;
    let pitr_total = checkpoints.len();
    for (target_lsn, expected) in &checkpoints {
        let recovered = pitr.recover_to_lsn(&store, *target_lsn)?;
        if &recovered == expected {
            pitr_exact += 1;
        }
    }

    let clean_scrub = Scrubber::scrub(&store);
    let scrub_clean_checked = if clean_scrub.is_clean() {
        clean_scrub.chunks_checked
    } else {
        0
    };

    let digests = store.all_digests();
    let bitrot_injected = 3usize.min(digests.len());
    for i in 0..bitrot_injected {
        Scrubber::inject_bit_flip(&store, &digests[i], 28 + i)?;
    }
    let dirty_scrub = Scrubber::scrub(&store);
    let bitrot_detected = dirty_scrub.corrupted.len();

    let head = chain.verify().map_err(|_| "clean chain failed verify")?;
    let chain_head_prefix = hex_digest(&head)[0..16].to_string();

    let mut tamper_detected = 0usize;
    let mut c_mod = chain.clone();
    c_mod.entries_mut()[2].payload_hash[0] ^= 0xff;
    if c_mod.verify().is_err() {
        tamper_detected += 1;
    }
    let mut c_del = chain.clone();
    c_del.entries_mut().remove(3);
    if c_del.verify().is_err() {
        tamper_detected += 1;
    }
    let mut c_swap = chain.clone();
    c_swap.entries_mut().swap(1, 2);
    if c_swap.verify().is_err() {
        tamper_detected += 1;
    }

    let unique_chunks = store.unique_chunks();
    let dedup_ratio = store.dedup_ratio();
    let snapshots = pitr.snapshots().len();
    let chain_entries = chain.len();

    let _ = std::fs::remove_dir_all(&base_dir);

    Ok(SecurityReport {
        seed,
        sha256_nist_ok,
        active_key_id,
        rekeyed_chunks,
        snapshots,
        unique_chunks,
        dedup_ratio,
        pitr_exact,
        pitr_total,
        scrub_clean_checked,
        bitrot_detected,
        bitrot_injected,
        chain_entries,
        chain_head_prefix,
        tamper_detected,
        tamper_tests: 3,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tamper_evident_chain_detects_modify_delete_reorder() {
        let mut chain = TamperEvidentChain::new();
        chain.append(1, "INIT", b"genesis");
        chain.append(2, "PUT", b"k1=v1");
        chain.append(3, "PUT", b"k2=v2");
        chain.append(4, "SNAPSHOT", b"snap-1");
        assert!(chain.verify().is_ok());

        let mut modified = chain.clone();
        modified.entries_mut()[1].action = "DELETE".to_string();
        assert!(matches!(
            modified.verify(),
            Err(ChainError::HashMismatch { seq: 1 })
        ));

        let mut deleted = chain.clone();
        deleted.entries_mut().remove(1);
        assert!(matches!(
            deleted.verify(),
            Err(ChainError::SequenceGap {
                expected: 1,
                found: 2
            })
        ));

        let mut reordered = chain.clone();
        reordered.entries_mut().swap(1, 2);
        assert!(reordered.verify().is_err());
    }

    #[test]
    fn security_selftest_end_to_end() {
        let report = selftest_security(42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
