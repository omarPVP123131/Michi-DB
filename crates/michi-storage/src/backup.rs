use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use michi_wal::{xxhash64, WalOp};

use crate::crypto_rest::{hex_digest, sha256, RestKeyRing};

pub struct ChunkStore {
    dir: PathBuf,
    ring: RestKeyRing,
    present: BTreeSet<[u8; 32]>,
    logical_bytes: u64,
    physical_bytes: u64,
    dedup_hits: u64,
    writes: u64,
}

impl ChunkStore {
    pub fn open(dir: &Path, ring: RestKeyRing) -> Result<Self, &'static str> {
        let chunks_dir = dir.join("chunks");
        std::fs::create_dir_all(&chunks_dir).map_err(|_| "failed to create chunk dir")?;
        Ok(Self {
            dir: chunks_dir,
            ring,
            present: BTreeSet::new(),
            logical_bytes: 0,
            physical_bytes: 0,
            dedup_hits: 0,
            writes: 0,
        })
    }

    pub fn keyring_mut(&mut self) -> &mut RestKeyRing {
        &mut self.ring
    }

    pub fn active_key_id(&self) -> u32 {
        self.ring.active_key_id()
    }

    pub fn chunk_path(&self, digest: &[u8; 32]) -> PathBuf {
        self.dir.join(format!("{}.chk", hex_digest(digest)))
    }

    pub fn all_digests(&self) -> Vec<[u8; 32]> {
        self.present.iter().copied().collect()
    }

    pub fn logical_bytes(&self) -> u64 {
        self.logical_bytes
    }

    pub fn physical_bytes(&self) -> u64 {
        self.physical_bytes
    }

    pub fn dedup_hits(&self) -> u64 {
        self.dedup_hits
    }

    pub fn unique_chunks(&self) -> usize {
        self.present.len()
    }

    pub fn dedup_ratio(&self) -> f64 {
        if self.physical_bytes == 0 {
            1.0
        } else {
            (self.logical_bytes as f64) / (self.physical_bytes as f64)
        }
    }

    fn derive_nonce(digest: &[u8; 32], key_id: u32) -> [u8; 12] {
        let mut buf = Vec::with_capacity(36);
        buf.extend_from_slice(digest);
        buf.extend_from_slice(&key_id.to_le_bytes());
        let h = sha256(&buf);
        let mut n = [0u8; 12];
        n.copy_from_slice(&h[0..12]);
        n
    }

    pub fn put_chunk(&mut self, plaintext: &[u8]) -> Result<([u8; 32], bool), &'static str> {
        let digest = sha256(plaintext);
        self.logical_bytes += plaintext.len() as u64;
        if self.present.contains(&digest) {
            self.dedup_hits += 1;
            return Ok((digest, true));
        }
        let nonce = Self::derive_nonce(&digest, self.ring.active_key_id());
        let encrypted = self.ring.encrypt_block(&digest, nonce, plaintext)?;
        let path = self.chunk_path(&digest);
        std::fs::write(&path, &encrypted).map_err(|_| "failed to write encrypted chunk")?;
        self.physical_bytes += plaintext.len() as u64;
        self.present.insert(digest);
        self.writes += 1;
        Ok((digest, false))
    }

    pub fn get_chunk(&self, digest: &[u8; 32]) -> Result<(u32, Vec<u8>), &'static str> {
        let path = self.chunk_path(digest);
        let raw = std::fs::read(&path).map_err(|_| "chunk missing on disk")?;
        let (key_id, pt) = self.ring.decrypt_block(digest, &raw)?;
        if sha256(&pt) != *digest {
            return Err("chunk digest mismatch after decrypt");
        }
        Ok((key_id, pt))
    }

    pub fn rekey_all(&mut self) -> Result<usize, &'static str> {
        let target_key = self.ring.active_key_id();
        let digests: Vec<[u8; 32]> = self.present.iter().copied().collect();
        let mut rekeyed = 0usize;
        for digest in digests {
            let path = self.chunk_path(&digest);
            let raw = std::fs::read(&path).map_err(|_| "chunk missing during rekey")?;
            let (old_kid, pt) = self.ring.decrypt_block(&digest, &raw)?;
            if sha256(&pt) != digest {
                return Err("chunk corrupted during rekey");
            }
            if old_kid != target_key {
                let nonce = Self::derive_nonce(&digest, target_key);
                let updated = self.ring.encrypt_block(&digest, nonce, &pt)?;
                std::fs::write(&path, &updated).map_err(|_| "failed to rewrite rekeyed chunk")?;
                rekeyed += 1;
            }
        }
        Ok(rekeyed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotManifest {
    pub id: u64,
    pub base_id: Option<u64>,
    pub lsn: u64,
    pub chunk_digests: Vec<[u8; 32]>,
    pub new_chunks: usize,
    pub reused_chunks: usize,
    pub state_hash: [u8; 32],
}

const CDC_MASK: u64 = 0x0f;
const CDC_MAX_ENTRIES: usize = 32;

fn encode_kv_page(entries: &[(&Vec<u8>, &Vec<u8>)]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (k, v) in entries {
        buf.extend_from_slice(&(k.len() as u32).to_le_bytes());
        buf.extend_from_slice(k);
        buf.extend_from_slice(&(v.len() as u32).to_le_bytes());
        buf.extend_from_slice(v);
    }
    buf
}

fn decode_kv_page(raw: &[u8], out: &mut BTreeMap<Vec<u8>, Vec<u8>>) -> Result<(), &'static str> {
    if raw.len() < 4 {
        return Err("snapshot page truncated");
    }
    let mut b4 = [0u8; 4];
    b4.copy_from_slice(&raw[0..4]);
    let count = u32::from_le_bytes(b4) as usize;
    let mut pos = 4usize;
    for _ in 0..count {
        if pos + 4 > raw.len() {
            return Err("snapshot key len truncated");
        }
        b4.copy_from_slice(&raw[pos..pos + 4]);
        let klen = u32::from_le_bytes(b4) as usize;
        pos += 4;
        if pos + klen + 4 > raw.len() {
            return Err("snapshot key body truncated");
        }
        let key = raw[pos..pos + klen].to_vec();
        pos += klen;
        b4.copy_from_slice(&raw[pos..pos + 4]);
        let vlen = u32::from_le_bytes(b4) as usize;
        pos += 4;
        if pos + vlen > raw.len() {
            return Err("snapshot value body truncated");
        }
        let val = raw[pos..pos + vlen].to_vec();
        pos += vlen;
        out.insert(key, val);
    }
    if pos != raw.len() {
        return Err("snapshot page trailing bytes");
    }
    Ok(())
}

pub fn hash_kv_state(state: &BTreeMap<Vec<u8>, Vec<u8>>) -> [u8; 32] {
    let mut flat = Vec::new();
    for (k, v) in state {
        flat.extend_from_slice(&(k.len() as u32).to_le_bytes());
        flat.extend_from_slice(k);
        flat.extend_from_slice(&(v.len() as u32).to_le_bytes());
        flat.extend_from_slice(v);
    }
    sha256(&flat)
}

pub fn take_incremental_snapshot(
    store: &mut ChunkStore,
    id: u64,
    base_id: Option<u64>,
    lsn: u64,
    state: &BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<SnapshotManifest, &'static str> {
    let mut chunk_digests = Vec::new();
    let mut new_chunks = 0usize;
    let mut reused_chunks = 0usize;
    let mut page_entries: Vec<(&Vec<u8>, &Vec<u8>)> = Vec::with_capacity(CDC_MAX_ENTRIES);

    for (k, v) in state {
        page_entries.push((k, v));
        let is_boundary =
            (xxhash64(k, 0x517c) & CDC_MASK) == 0 || page_entries.len() >= CDC_MAX_ENTRIES;
        if is_boundary {
            let page = encode_kv_page(&page_entries);
            let (digest, was_dedup) = store.put_chunk(&page)?;
            chunk_digests.push(digest);
            if was_dedup {
                reused_chunks += 1;
            } else {
                new_chunks += 1;
            }
            page_entries.clear();
        }
    }
    if !page_entries.is_empty() {
        let page = encode_kv_page(&page_entries);
        let (digest, was_dedup) = store.put_chunk(&page)?;
        chunk_digests.push(digest);
        if was_dedup {
            reused_chunks += 1;
        } else {
            new_chunks += 1;
        }
    }

    Ok(SnapshotManifest {
        id,
        base_id,
        lsn,
        chunk_digests,
        new_chunks,
        reused_chunks,
        state_hash: hash_kv_state(state),
    })
}

pub fn restore_snapshot(
    store: &ChunkStore,
    manifest: &SnapshotManifest,
) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, &'static str> {
    let mut state = BTreeMap::new();
    for digest in &manifest.chunk_digests {
        let (_, page) = store.get_chunk(digest)?;
        decode_kv_page(&page, &mut state)?;
    }
    if hash_kv_state(&state) != manifest.state_hash {
        return Err("restored snapshot state hash mismatch");
    }
    Ok(state)
}

#[derive(Clone, Debug)]
pub struct ArchivedWalEntry {
    pub lsn: u64,
    pub op: WalOp,
}

#[derive(Default)]
pub struct PitrManager {
    snapshots: Vec<SnapshotManifest>,
    wal_archive: Vec<ArchivedWalEntry>,
}

impl PitrManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_wal(&mut self, lsn: u64, op: WalOp) {
        self.wal_archive.push(ArchivedWalEntry { lsn, op });
    }

    pub fn record_snapshot(&mut self, manifest: SnapshotManifest) {
        self.snapshots.push(manifest);
    }

    pub fn snapshots(&self) -> &[SnapshotManifest] {
        &self.snapshots
    }

    pub fn recover_to_lsn(
        &self,
        store: &ChunkStore,
        target_lsn: u64,
    ) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, &'static str> {
        let base_snap = self
            .snapshots
            .iter()
            .filter(|s| s.lsn <= target_lsn)
            .max_by_key(|s| s.lsn);

        let (mut state, start_lsn) = match base_snap {
            Some(snap) => (restore_snapshot(store, snap)?, snap.lsn),
            None => (BTreeMap::new(), 0),
        };

        for entry in &self.wal_archive {
            if entry.lsn > start_lsn && entry.lsn <= target_lsn {
                match &entry.op {
                    WalOp::Put { key, value } => {
                        state.insert(key.clone(), value.clone());
                    }
                    WalOp::Delete { key } => {
                        state.remove(key);
                    }
                }
            }
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_dedup_and_pitr_exact_recovery() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("michi-backup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let ring = RestKeyRing::new(sha256(b"kek"), sha256(b"dek1"));
        let mut store = ChunkStore::open(&dir, ring).unwrap();
        let mut pitr = PitrManager::new();

        let mut live = BTreeMap::new();
        let mut history: Vec<(u64, BTreeMap<Vec<u8>, Vec<u8>>)> = Vec::new();
        let mut lsn = 0u64;

        for i in 0..320u32 {
            lsn += 1;
            let k = format!("k:{:04}", i).into_bytes();
            let v = format!("val-init-{:04}-padding-data-for-chunks", i).into_bytes();
            live.insert(k.clone(), v.clone());
            pitr.record_wal(lsn, WalOp::Put { key: k, value: v });
            if lsn == 100 || lsn == 320 {
                history.push((lsn, live.clone()));
            }
        }
        let s1 = take_incremental_snapshot(&mut store, 1, None, lsn, &live).unwrap();
        pitr.record_snapshot(s1.clone());

        for i in 0..16u32 {
            lsn += 1;
            let k = format!("k:{:04}", i).into_bytes();
            let v = format!("val-v2-{:04}-updated", i).into_bytes();
            live.insert(k.clone(), v.clone());
            pitr.record_wal(lsn, WalOp::Put { key: k, value: v });
        }
        history.push((lsn, live.clone()));
        let s2 = take_incremental_snapshot(&mut store, 2, Some(1), lsn, &live).unwrap();
        assert!(s2.reused_chunks >= 18);
        pitr.record_snapshot(s2);

        for i in 16..24u32 {
            lsn += 1;
            let k = format!("k:{:04}", i).into_bytes();
            live.remove(&k);
            pitr.record_wal(lsn, WalOp::Delete { key: k });
        }
        history.push((lsn, live.clone()));
        let s3 = take_incremental_snapshot(&mut store, 3, Some(2), lsn, &live).unwrap();
        assert!(s3.reused_chunks >= 18);
        pitr.record_snapshot(s3);

        assert!(store.dedup_ratio() > 2.0);
        for (target_lsn, expected) in history {
            let recovered = pitr.recover_to_lsn(&store, target_lsn).unwrap();
            assert_eq!(recovered, expected);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
