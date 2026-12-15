use std::collections::BTreeMap;

use crate::tso::Timestamp;

pub type TxnId = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VersionValue {
    Put(Vec<u8>),
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub commit_ts: Timestamp,
    pub txn_id: TxnId,
    pub value: VersionValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GcReport {
    pub watermark_ts: Timestamp,
    pub versions_removed: usize,
    pub tombstones_reclaimed: usize,
    pub versions_remaining: usize,
}

#[derive(Clone, Debug, Default)]
pub struct MvccStore {
    versions: BTreeMap<Vec<u8>, Vec<Version>>,
    max_commit_ts: Timestamp,
}

impl MvccStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply_commit(
        &mut self,
        txn_id: TxnId,
        commit_ts: Timestamp,
        writes: &[(Vec<u8>, VersionValue)],
    ) {
        if commit_ts > self.max_commit_ts {
            self.max_commit_ts = commit_ts;
        }
        for (key, value) in writes {
            let chain = self.versions.entry(key.clone()).or_insert_with(Vec::new);
            let version = Version {
                commit_ts,
                txn_id,
                value: value.clone(),
            };
            match chain.last() {
                Some(last) if last.commit_ts > commit_ts => {
                    let pos = chain.partition_point(|v| v.commit_ts <= commit_ts);
                    chain.insert(pos, version);
                }
                _ => chain.push(version),
            }
        }
    }

    pub fn read(&self, key: &[u8], read_ts: Timestamp) -> Option<Vec<u8>> {
        let chain = self.versions.get(key)?;
        let pos = chain.partition_point(|v| v.commit_ts <= read_ts);
        if pos == 0 {
            return None;
        }
        match &chain[pos - 1].value {
            VersionValue::Put(bytes) => Some(bytes.clone()),
            VersionValue::Delete => None,
        }
    }

    pub fn latest_commit_ts(&self, key: &[u8]) -> Option<Timestamp> {
        self.versions
            .get(key)
            .and_then(|chain| chain.last().map(|v| v.commit_ts))
    }

    pub fn scan(&self, read_ts: Timestamp) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut out = Vec::new();
        for (key, chain) in &self.versions {
            let pos = chain.partition_point(|v| v.commit_ts <= read_ts);
            if pos > 0 {
                if let VersionValue::Put(bytes) = &chain[pos - 1].value {
                    out.push((key.clone(), bytes.clone()));
                }
            }
        }
        out
    }

    pub fn range(&self, start: &[u8], end: &[u8], read_ts: Timestamp) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut out = Vec::new();
        for (key, chain) in &self.versions {
            if key.as_slice() < start {
                continue;
            }
            if key.as_slice() >= end {
                break;
            }
            let pos = chain.partition_point(|v| v.commit_ts <= read_ts);
            if pos > 0 {
                if let VersionValue::Put(bytes) = &chain[pos - 1].value {
                    out.push((key.clone(), bytes.clone()));
                }
            }
        }
        out
    }

    pub fn version_count(&self) -> usize {
        self.versions.values().map(|c| c.len()).sum()
    }

    pub fn key_count(&self) -> usize {
        self.versions.len()
    }

    pub fn max_commit_ts(&self) -> Timestamp {
        self.max_commit_ts
    }

    pub fn gc(&mut self, watermark_ts: Timestamp) -> GcReport {
        let mut versions_removed = 0usize;
        let mut tombstones_reclaimed = 0usize;
        let mut empty_keys = Vec::new();

        for (key, chain) in self.versions.iter_mut() {
            let visible_count = chain.partition_point(|v| v.commit_ts <= watermark_ts);
            if visible_count > 1 {
                let drop_n = visible_count - 1;
                chain.drain(0..drop_n);
                versions_removed += drop_n;
            }
            if chain.len() == 1
                && chain[0].commit_ts <= watermark_ts
                && chain[0].value == VersionValue::Delete
            {
                empty_keys.push(key.clone());
                versions_removed += 1;
                tombstones_reclaimed += 1;
            }
        }

        for key in empty_keys {
            self.versions.remove(&key);
        }

        GcReport {
            watermark_ts,
            versions_removed,
            tombstones_reclaimed,
            versions_remaining: self.version_count(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiversion_reads_and_snapshot_scans() {
        let mut store = MvccStore::new();
        store.apply_commit(
            1,
            10,
            &[
                (b"a".to_vec(), VersionValue::Put(b"a1".to_vec())),
                (b"b".to_vec(), VersionValue::Put(b"b1".to_vec())),
            ],
        );
        store.apply_commit(
            2,
            20,
            &[
                (b"a".to_vec(), VersionValue::Put(b"a2".to_vec())),
                (b"b".to_vec(), VersionValue::Delete),
                (b"c".to_vec(), VersionValue::Put(b"c1".to_vec())),
            ],
        );

        assert_eq!(store.read(b"a", 9), None);
        assert_eq!(store.read(b"a", 10), Some(b"a1".to_vec()));
        assert_eq!(store.read(b"a", 19), Some(b"a1".to_vec()));
        assert_eq!(store.read(b"a", 20), Some(b"a2".to_vec()));
        assert_eq!(store.read(b"b", 15), Some(b"b1".to_vec()));
        assert_eq!(store.read(b"b", 20), None);
        assert_eq!(store.latest_commit_ts(b"b"), Some(20));

        assert_eq!(
            store.scan(15),
            vec![
                (b"a".to_vec(), b"a1".to_vec()),
                (b"b".to_vec(), b"b1".to_vec()),
            ]
        );
        assert_eq!(
            store.scan(25),
            vec![
                (b"a".to_vec(), b"a2".to_vec()),
                (b"c".to_vec(), b"c1".to_vec()),
            ]
        );
        assert_eq!(store.version_count(), 5);
    }

    #[test]
    fn gc_prunes_obsolete_versions_and_reclaims_sole_tombstones() {
        let mut store = MvccStore::new();
        store.apply_commit(1, 10, &[(b"a".to_vec(), VersionValue::Put(b"v1".to_vec()))]);
        store.apply_commit(2, 20, &[(b"a".to_vec(), VersionValue::Put(b"v2".to_vec()))]);
        store.apply_commit(3, 30, &[(b"a".to_vec(), VersionValue::Put(b"v3".to_vec()))]);
        store.apply_commit(4, 15, &[(b"dead".to_vec(), VersionValue::Put(b"x".to_vec()))]);
        store.apply_commit(5, 25, &[(b"dead".to_vec(), VersionValue::Delete)]);

        let rep = store.gc(25);
        assert_eq!(rep.versions_removed, 3);
        assert_eq!(rep.tombstones_reclaimed, 1);
        assert_eq!(rep.versions_remaining, 2);
        assert_eq!(store.read(b"a", 25), Some(b"v2".to_vec()));
        assert_eq!(store.read(b"a", 30), Some(b"v3".to_vec()));
        assert_eq!(store.read(b"dead", 25), None);
        assert_eq!(store.key_count(), 1);
    }
}
