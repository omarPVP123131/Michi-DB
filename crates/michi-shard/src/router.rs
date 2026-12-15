use std::collections::BTreeMap;

use michi_core::NodeId;
use michi_wal::xxhash64;

pub type ShardId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartitionScheme {
    Range,
    Hash { buckets: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShardError {
    StaleEpoch { expected: u64, got: u64 },
    UnknownShard(ShardId),
    NotAdjacent,
    CannotSplit,
    InvalidConfig,
}

#[derive(Clone, Debug)]
pub struct Tablet {
    pub id: ShardId,
    pub start_key: Option<Vec<u8>>,
    pub end_key: Option<Vec<u8>>,
    pub epoch: u64,
    pub replicas: Vec<NodeId>,
    pub leader: NodeId,
    pub data: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl Tablet {
    pub fn contains(&self, key: &[u8]) -> bool {
        let ge_start = match &self.start_key {
            None => true,
            Some(s) => key >= s.as_slice(),
        };
        let lt_end = match &self.end_key {
            None => true,
            Some(e) => key < e.as_slice(),
        };
        ge_start && lt_end
    }

    pub fn median_key(&self) -> Option<Vec<u8>> {
        if self.data.len() < 2 {
            return None;
        }
        let mid = self.data.len() / 2;
        self.data.keys().nth(mid).cloned()
    }
}

pub fn hash_route(key: &[u8], buckets: usize) -> usize {
    assert!(buckets > 0);
    (xxhash64(key, 0) as usize) % buckets
}

pub fn verify_range_coverage(tablets: &[Tablet]) -> bool {
    if tablets.is_empty() {
        return false;
    }
    if tablets[0].start_key.is_some() {
        return false;
    }
    if tablets.last().unwrap().end_key.is_some() {
        return false;
    }
    for i in 0..(tablets.len() - 1) {
        match (&tablets[i].end_key, &tablets[i + 1].start_key) {
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
    }
    for t in tablets {
        for k in t.data.keys() {
            if !t.contains(k) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_partitioning_distributes_uniformly_across_eight_shards() {
        let mut counts = [0usize; 8];
        for i in 0..1000u64 {
            let key = format!("seq-key-{:06}", i);
            counts[hash_route(key.as_bytes(), 8)] += 1;
        }
        for c in counts {
            assert!(c > 85 && c < 165, "skewed bucket count: {}", c);
        }
    }
}
