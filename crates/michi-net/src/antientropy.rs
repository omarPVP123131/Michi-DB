use std::collections::BTreeMap;

use michi_core::NodeId;
use michi_wal::xxhash64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MerkleTree {
    buckets: usize,
    nodes: Vec<u64>,
}

impl MerkleTree {
    pub fn build(data: &BTreeMap<Vec<u8>, Vec<u8>>, buckets: usize) -> Self {
        let leaf_count = buckets.next_power_of_two().max(2);
        let mut per_bucket: Vec<Vec<(&[u8], &[u8])>> = vec![Vec::new(); leaf_count];
        for (k, v) in data {
            let idx = (xxhash64(k, 0) as usize) % leaf_count;
            per_bucket[idx].push((k.as_slice(), v.as_slice()));
        }

        let mut nodes = vec![0u64; leaf_count * 2];
        for (b, items) in per_bucket.iter().enumerate() {
            let mut acc = Vec::new();
            for &(k, v) in items {
                acc.extend_from_slice(&(k.len() as u32).to_le_bytes());
                acc.extend_from_slice(k);
                acc.extend_from_slice(&(v.len() as u32).to_le_bytes());
                acc.extend_from_slice(v);
            }
            nodes[leaf_count + b] = xxhash64(&acc, b as u64);
        }

        for i in (1..leaf_count).rev() {
            let mut pair = [0u8; 16];
            pair[0..8].copy_from_slice(&nodes[2 * i].to_le_bytes());
            pair[8..16].copy_from_slice(&nodes[2 * i + 1].to_le_bytes());
            nodes[i] = xxhash64(&pair, i as u64);
        }

        Self {
            buckets: leaf_count,
            nodes,
        }
    }

    pub fn root_hash(&self) -> u64 {
        self.nodes[1]
    }

    pub fn bucket_of(&self, key: &[u8]) -> usize {
        (xxhash64(key, 0) as usize) % self.buckets
    }

    pub fn diff_buckets(&self, other: &MerkleTree) -> Vec<usize> {
        assert_eq!(self.buckets, other.buckets);
        let mut diff = Vec::new();
        self.diff_rec(other, 1, &mut diff);
        diff
    }

    fn diff_rec(&self, other: &MerkleTree, idx: usize, out: &mut Vec<usize>) {
        if self.nodes[idx] == other.nodes[idx] {
            return;
        }
        if idx >= self.buckets {
            out.push(idx - self.buckets);
            return;
        }
        self.diff_rec(other, 2 * idx, out);
        self.diff_rec(other, 2 * idx + 1, out);
    }
}

pub fn merkle_repair(
    source: &BTreeMap<Vec<u8>, Vec<u8>>,
    target: &mut BTreeMap<Vec<u8>, Vec<u8>>,
    buckets: usize,
) -> usize {
    let ts = MerkleTree::build(source, buckets);
    let tt = MerkleTree::build(target, buckets);
    let diff = ts.diff_buckets(&tt);
    if diff.is_empty() {
        return 0;
    }
    let mut repaired = 0usize;
    for (k, v) in source {
        let b = ts.bucket_of(k);
        if diff.contains(&b) && target.get(k) != Some(v) {
            target.insert(k.clone(), v.clone());
            repaired += 1;
        }
    }
    let stale: Vec<Vec<u8>> = target
        .keys()
        .filter(|k| diff.contains(&ts.bucket_of(k)) && !source.contains_key(*k))
        .cloned()
        .collect();
    for k in stale {
        target.remove(&k);
        repaired += 1;
    }
    repaired
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub target: NodeId,
    pub key: Vec<u8>,
    pub value: Option<Vec<u8>>,
    pub version: u64,
}

#[derive(Clone, Debug, Default)]
pub struct HintedHandoff {
    queues: BTreeMap<NodeId, Vec<Hint>>,
}

impl HintedHandoff {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&mut self, hint: Hint) {
        self.queues
            .entry(hint.target)
            .or_insert_with(Vec::new)
            .push(hint);
    }

    pub fn pending_for(&self, target: NodeId) -> usize {
        self.queues.get(&target).map(|v| v.len()).unwrap_or(0)
    }

    pub fn drain_for(&mut self, target: NodeId) -> Vec<Hint> {
        self.queues.remove(&target).unwrap_or_default()
    }

    pub fn replay_into(
        &mut self,
        target: NodeId,
        store: &mut BTreeMap<Vec<u8>, (Vec<u8>, u64)>,
    ) -> usize {
        let hints = self.drain_for(target);
        let mut applied = 0usize;
        for hint in hints {
            let current_ver = store.get(&hint.key).map(|(_, ver)| *ver).unwrap_or(0);
            if hint.version >= current_ver {
                match hint.value {
                    Some(v) => {
                        store.insert(hint.key, (v, hint.version));
                    }
                    None => {
                        store.remove(&hint.key);
                    }
                }
                applied += 1;
            }
        }
        applied
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadRepairPlan {
    pub winner: Option<(Vec<u8>, u64)>,
    pub repairs: Vec<(NodeId, Vec<u8>, u64)>,
}

pub fn plan_read_repair(
    responses: &[(NodeId, Option<(Vec<u8>, u64)>)],
) -> ReadRepairPlan {
    let mut best: Option<(Vec<u8>, u64)> = None;
    for (_, item) in responses {
        if let Some((val, ver)) = item {
            match &best {
                None => best = Some((val.clone(), *ver)),
                Some((_, bver)) if *ver > *bver => best = Some((val.clone(), *ver)),
                _ => {}
            }
        }
    }
    let mut repairs = Vec::new();
    if let Some((ref wval, wver)) = best {
        for (node, item) in responses {
            let needs_repair = match item {
                None => true,
                Some((v, ver)) => *ver < wver || v != wval,
            };
            if needs_repair {
                repairs.push((*node, wval.clone(), wver));
            }
        }
    }
    ReadRepairPlan {
        winner: best,
        repairs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merkle_anti_entropy_repairs_only_diverging_keys() {
        let mut src = BTreeMap::new();
        for i in 0..64u64 {
            src.insert(
                format!("k{:03}", i).into_bytes(),
                format!("v{:03}", i).into_bytes(),
            );
        }
        let mut dst = src.clone();
        dst.insert(b"k017".to_vec(), b"stale".to_vec());
        dst.remove(b"k042".as_slice());

        let t1 = MerkleTree::build(&src, 16);
        let t2 = MerkleTree::build(&dst, 16);
        assert_ne!(t1.root_hash(), t2.root_hash());
        assert!(t1.diff_buckets(&t2).len() <= 2);

        let repaired = merkle_repair(&src, &mut dst, 16);
        assert_eq!(repaired, 2);
        assert_eq!(src, dst);
        assert_eq!(
            MerkleTree::build(&src, 16).root_hash(),
            MerkleTree::build(&dst, 16).root_hash()
        );
    }

    #[test]
    fn hinted_handoff_and_read_repair_converge_lagging_replicas() {
        let mut hh = HintedHandoff::new();
        hh.enqueue(Hint {
            target: 3,
            key: b"a".to_vec(),
            value: Some(b"v2".to_vec()),
            version: 2,
        });
        let mut replica3 = BTreeMap::new();
        replica3.insert(b"a".to_vec(), (b"v1".to_vec(), 1));
        assert_eq!(hh.replay_into(3, &mut replica3), 1);
        assert_eq!(replica3[b"a".as_slice()], (b"v2".to_vec(), 2));

        let plan = plan_read_repair(&[
            (1, Some((b"fresh".to_vec(), 9))),
            (2, Some((b"old".to_vec(), 4))),
            (3, None),
        ]);
        assert_eq!(plan.winner, Some((b"fresh".to_vec(), 9)));
        assert_eq!(plan.repairs.len(), 2);
    }
}
