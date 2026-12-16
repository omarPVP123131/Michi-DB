use std::collections::BTreeMap;

use crate::hlc::{Hlc, HlcTimestamp};
use crate::router::hash_route;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PercolatorLock {
    pub primary_key: Vec<u8>,
    pub start_ts: HlcTimestamp,
    pub ttl_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PercolatorError {
    WriteConflict { key: Vec<u8> },
    Locked { key: Vec<u8>, primary: Vec<u8> },
    PrimaryLockMissing,
    EmptyTxn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockResolution {
    NoLock,
    StillActive,
    RolledForward { commit_ts: HlcTimestamp },
    RolledBack,
}

#[derive(Clone, Debug, Default)]
pub struct PercolatorShard {
    data: BTreeMap<Vec<u8>, BTreeMap<HlcTimestamp, Option<Vec<u8>>>>,
    write: BTreeMap<Vec<u8>, BTreeMap<HlcTimestamp, HlcTimestamp>>,
    locks: BTreeMap<Vec<u8>, PercolatorLock>,
}

impl PercolatorShard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn prewrite(
        &mut self,
        key: Vec<u8>,
        value: Option<Vec<u8>>,
        primary_key: Vec<u8>,
        start_ts: HlcTimestamp,
        ttl_ms: u64,
    ) -> Result<(), PercolatorError> {
        if let Some(writes) = self.write.get(&key) {
            if let Some((&latest_commit, _)) = writes.iter().next_back() {
                if latest_commit >= start_ts {
                    return Err(PercolatorError::WriteConflict { key });
                }
            }
        }
        if let Some(existing) = self.locks.get(&key) {
            return Err(PercolatorError::Locked {
                key,
                primary: existing.primary_key.clone(),
            });
        }

        self.data
            .entry(key.clone())
            .or_insert_with(BTreeMap::new)
            .insert(start_ts, value);
        self.locks.insert(
            key,
            PercolatorLock {
                primary_key,
                start_ts,
                ttl_ms,
            },
        );
        Ok(())
    }

    pub fn commit_key(
        &mut self,
        key: &[u8],
        start_ts: HlcTimestamp,
        commit_ts: HlcTimestamp,
    ) -> Result<(), PercolatorError> {
        match self.locks.get(key) {
            Some(lock) if lock.start_ts == start_ts => {}
            _ => return Err(PercolatorError::PrimaryLockMissing),
        }
        self.locks.remove(key);
        self.write
            .entry(key.to_vec())
            .or_insert_with(BTreeMap::new)
            .insert(commit_ts, start_ts);
        Ok(())
    }

    pub fn rollback_key(&mut self, key: &[u8], start_ts: HlcTimestamp) {
        let should_unlock = self
            .locks
            .get(key)
            .map(|l| l.start_ts == start_ts)
            .unwrap_or(false);
        if should_unlock {
            self.locks.remove(key);
        }
        if let Some(versions) = self.data.get_mut(key) {
            versions.remove(&start_ts);
        }
    }

    pub fn find_commit_ts_for(&self, key: &[u8], start_ts: HlcTimestamp) -> Option<HlcTimestamp> {
        let writes = self.write.get(key)?;
        for (&commit_ts, &st) in writes.iter().rev() {
            if st == start_ts {
                return Some(commit_ts);
            }
        }
        None
    }

    pub fn get_lock(&self, key: &[u8]) -> Option<PercolatorLock> {
        self.locks.get(key).cloned()
    }

    pub fn read(&self, key: &[u8], read_ts: HlcTimestamp) -> Result<Option<Vec<u8>>, PercolatorError> {
        if let Some(lock) = self.locks.get(key) {
            if lock.start_ts <= read_ts {
                return Err(PercolatorError::Locked {
                    key: key.to_vec(),
                    primary: lock.primary_key.clone(),
                });
            }
        }
        let writes = match self.write.get(key) {
            Some(w) => w,
            None => return Ok(None),
        };
        let mut latest_start: Option<HlcTimestamp> = None;
        for (&commit_ts, &start_ts) in writes.iter().rev() {
            if commit_ts <= read_ts {
                latest_start = Some(start_ts);
                break;
            }
        }
        let start_ts = match latest_start {
            Some(st) => st,
            None => return Ok(None),
        };
        Ok(self
            .data
            .get(key)
            .and_then(|d| d.get(&start_ts))
            .cloned()
            .flatten())
    }

    pub fn scan_prefix(&self, prefix: &[u8], read_ts: HlcTimestamp) -> Result<Vec<(Vec<u8>, Vec<u8>)>, PercolatorError> {
        let mut out = Vec::new();
        for key in self.write.keys() {
            if !key.starts_with(prefix) {
                continue;
            }
            if let Some(val) = self.read(key, read_ts)? {
                out.push((key.clone(), val));
            }
        }
        Ok(out)
    }

    pub fn active_lock_count(&self) -> usize {
        self.locks.len()
    }
}

pub struct PercolatorCluster {
    shards: Vec<PercolatorShard>,
    hlc: Hlc,
    wall_ms: u64,
    ttl_ms: u64,
    committed_txns: u64,
    aborted_txns: u64,
    roll_forwards: u64,
    roll_backs: u64,
}

impl PercolatorCluster {
    pub fn new(num_shards: usize, initial_ms: u64, ttl_ms: u64) -> Self {
        let count = num_shards.max(1);
        Self {
            shards: (0..count).map(|_| PercolatorShard::new()).collect(),
            hlc: Hlc::new(initial_ms, 500),
            wall_ms: initial_ms,
            ttl_ms,
            committed_txns: 0,
            aborted_txns: 0,
            roll_forwards: 0,
            roll_backs: 0,
        }
    }

    pub fn shard_for(&self, key: &[u8]) -> usize {
        hash_route(key, self.shards.len())
    }

    pub fn advance_wall(&mut self, delta_ms: u64) {
        self.wall_ms = self.wall_ms.saturating_add(delta_ms);
    }

    pub fn now_ts(&mut self) -> HlcTimestamp {
        self.hlc.now(self.wall_ms)
    }

    pub fn wall_ms(&self) -> u64 {
        self.wall_ms
    }

    pub fn read(&self, key: &[u8], read_ts: HlcTimestamp) -> Result<Option<Vec<u8>>, PercolatorError> {
        let s = self.shard_for(key);
        self.shards[s].read(key, read_ts)
    }

    pub fn read_with_recovery(
        &mut self,
        key: &[u8],
        read_ts: HlcTimestamp,
    ) -> Result<Option<Vec<u8>>, PercolatorError> {
        match self.read(key, read_ts) {
            Ok(val) => Ok(val),
            Err(PercolatorError::Locked { .. }) => {
                self.resolve_lock(key);
                self.read(key, read_ts)
            }
            Err(e) => Err(e),
        }
    }

    pub fn scan_prefix(&self, prefix: &[u8], read_ts: HlcTimestamp) -> Result<Vec<(Vec<u8>, Vec<u8>)>, PercolatorError> {
        let mut all = Vec::new();
        for shard in &self.shards {
            all.extend(shard.scan_prefix(prefix, read_ts)?);
        }
        all.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(all)
    }

    pub fn prewrite_all(
        &mut self,
        writes: &[(Vec<u8>, Option<Vec<u8>>)],
    ) -> Result<(HlcTimestamp, Vec<u8>), PercolatorError> {
        if writes.is_empty() {
            return Err(PercolatorError::EmptyTxn);
        }
        let start_ts = self.hlc.now(self.wall_ms);
        let primary = writes[0].0.clone();
        let mut prewritten: Vec<Vec<u8>> = Vec::with_capacity(writes.len());

        for (key, val) in writes {
            let s = self.shard_for(key);
            if let Err(err) = self.shards[s].prewrite(
                key.clone(),
                val.clone(),
                primary.clone(),
                start_ts,
                self.ttl_ms,
            ) {
                for done_key in prewritten {
                    let ds = self.shard_for(&done_key);
                    self.shards[ds].rollback_key(&done_key, start_ts);
                }
                self.aborted_txns += 1;
                return Err(err);
            }
            prewritten.push(key.clone());
        }
        Ok((start_ts, primary))
    }

    pub fn commit_primary_only(
        &mut self,
        primary: &[u8],
        start_ts: HlcTimestamp,
    ) -> Result<HlcTimestamp, PercolatorError> {
        let commit_ts = self.hlc.now(self.wall_ms);
        let ps = self.shard_for(primary);
        self.shards[ps].commit_key(primary, start_ts, commit_ts)?;
        self.committed_txns += 1;
        Ok(commit_ts)
    }

    pub fn execute_2pc(
        &mut self,
        writes: &[(Vec<u8>, Option<Vec<u8>>)],
    ) -> Result<HlcTimestamp, PercolatorError> {
        let (start_ts, primary) = self.prewrite_all(writes)?;
        let commit_ts = self.commit_primary_only(&primary, start_ts)?;
        for (key, _) in writes.iter().skip(1) {
            let s = self.shard_for(key);
            let _ = self.shards[s].commit_key(key, start_ts, commit_ts);
        }
        Ok(commit_ts)
    }

    pub fn resolve_lock(&mut self, key: &[u8]) -> LockResolution {
        let s = self.shard_for(key);
        let lock = match self.shards[s].get_lock(key) {
            Some(l) => l,
            None => return LockResolution::NoLock,
        };
        if self.wall_ms < lock.start_ts.physical_ms.saturating_add(lock.ttl_ms) {
            return LockResolution::StillActive;
        }
        let ps = self.shard_for(&lock.primary_key);
        if let Some(commit_ts) = self.shards[ps].find_commit_ts_for(&lock.primary_key, lock.start_ts)
        {
            let _ = self.shards[s].commit_key(key, lock.start_ts, commit_ts);
            self.roll_forwards += 1;
            LockResolution::RolledForward { commit_ts }
        } else {
            self.shards[ps].rollback_key(&lock.primary_key, lock.start_ts);
            self.shards[s].rollback_key(key, lock.start_ts);
            self.roll_backs += 1;
            LockResolution::RolledBack
        }
    }

    pub fn committed_txns(&self) -> u64 {
        self.committed_txns
    }

    pub fn aborted_txns(&self) -> u64 {
        self.aborted_txns
    }

    pub fn roll_forwards(&self) -> u64 {
        self.roll_forwards
    }

    pub fn roll_backs(&self) -> u64 {
        self.roll_backs
    }

    pub fn total_active_locks(&self) -> usize {
        self.shards.iter().map(|s| s.active_lock_count()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_before_primary_commit_rolls_back_and_crash_after_rolls_forward() {
        let mut cluster = PercolatorCluster::new(4, 1000, 50);
        cluster
            .execute_2pc(&[
                (b"a".to_vec(), Some(b"100".to_vec())),
                (b"b".to_vec(), Some(b"100".to_vec())),
            ])
            .unwrap();

        let (_st_abort, _prim_abort) = cluster
            .prewrite_all(&[
                (b"a".to_vec(), Some(b"50".to_vec())),
                (b"b".to_vec(), Some(b"150".to_vec())),
            ])
            .unwrap();
        cluster.advance_wall(60);
        assert_eq!(cluster.resolve_lock(b"b"), LockResolution::RolledBack);
        let ts1 = cluster.now_ts();
        assert_eq!(
            cluster.read_with_recovery(b"a", ts1).unwrap(),
            Some(b"100".to_vec())
        );
        assert_eq!(
            cluster.read_with_recovery(b"b", ts1).unwrap(),
            Some(b"100".to_vec())
        );

        let (st_commit, prim_commit) = cluster
            .prewrite_all(&[
                (b"a".to_vec(), Some(b"70".to_vec())),
                (b"b".to_vec(), Some(b"130".to_vec())),
            ])
            .unwrap();
        let cts = cluster.commit_primary_only(&prim_commit, st_commit).unwrap();
        cluster.advance_wall(60);
        assert_eq!(
            cluster.resolve_lock(b"b"),
            LockResolution::RolledForward { commit_ts: cts }
        );
        let ts2 = cluster.now_ts();
        assert_eq!(cluster.read(b"a", ts2).unwrap(), Some(b"70".to_vec()));
        assert_eq!(cluster.read(b"b", ts2).unwrap(), Some(b"130".to_vec()));
        assert_eq!(cluster.total_active_locks(), 0);
    }
}
