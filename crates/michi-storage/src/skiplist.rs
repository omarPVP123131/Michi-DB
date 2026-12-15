use std::cmp::Ordering;

use michi_rng::Pcg32;

const MAX_LEVEL: usize = 16;
const NIL: usize = usize::MAX;
const SKIPLIST_STREAM: u64 = 0x534b_4950_4c49_5354;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Value(Vec<u8>),
    Tombstone,
}

impl Entry {
    fn payload_len(&self) -> usize {
        match self {
            Entry::Value(bytes) => bytes.len(),
            Entry::Tombstone => 0,
        }
    }
}

struct Node {
    key: Vec<u8>,
    lsn: u64,
    entry: Entry,
    next: [usize; MAX_LEVEL],
}

fn cmp_key_lsn(a_key: &[u8], a_lsn: u64, b_key: &[u8], b_lsn: u64) -> Ordering {
    a_key.cmp(b_key).then_with(|| b_lsn.cmp(&a_lsn))
}

pub struct SkipList {
    nodes: Vec<Node>,
    max_level: usize,
    count: usize,
    approx_bytes: usize,
    rng: Pcg32,
}

impl SkipList {
    pub fn new(seed: u64) -> Self {
        let head = Node {
            key: Vec::new(),
            lsn: u64::MAX,
            entry: Entry::Tombstone,
            next: [NIL; MAX_LEVEL],
        };
        Self {
            nodes: vec![head],
            max_level: 1,
            count: 0,
            approx_bytes: 0,
            rng: Pcg32::new(seed, SKIPLIST_STREAM),
        }
    }

    fn random_level(&mut self) -> usize {
        let mut level = 1usize;
        while level < MAX_LEVEL && self.rng.below(4) == 0 {
            level += 1;
        }
        level
    }

    pub fn insert(&mut self, key: Vec<u8>, lsn: u64, entry: Entry) {
        let mut update = [0usize; MAX_LEVEL];
        let mut current = 0usize;

        for level in (0..self.max_level).rev() {
            loop {
                let next = self.nodes[current].next[level];
                if next == NIL {
                    break;
                }
                let ord = cmp_key_lsn(
                    &self.nodes[next].key,
                    self.nodes[next].lsn,
                    &key,
                    lsn,
                );
                if ord == Ordering::Less {
                    current = next;
                } else {
                    break;
                }
            }
            update[level] = current;
        }

        let candidate = self.nodes[current].next[0];
        if candidate != NIL
            && self.nodes[candidate].key == key
            && self.nodes[candidate].lsn == lsn
        {
            let old_len = self.nodes[candidate].entry.payload_len();
            let new_len = entry.payload_len();
            self.approx_bytes = self.approx_bytes.saturating_sub(old_len) + new_len;
            self.nodes[candidate].entry = entry;
            return;
        }

        let level = self.random_level();
        if level > self.max_level {
            for slot in update.iter_mut().take(level).skip(self.max_level) {
                *slot = 0;
            }
            self.max_level = level;
        }

        let added_bytes = key.len() + entry.payload_len() + 64;
        let new_index = self.nodes.len();
        let mut next_ptrs = [NIL; MAX_LEVEL];
        for lvl in 0..level {
            next_ptrs[lvl] = self.nodes[update[lvl]].next[lvl];
        }
        self.nodes.push(Node {
            key,
            lsn,
            entry,
            next: next_ptrs,
        });
        for lvl in 0..level {
            self.nodes[update[lvl]].next[lvl] = new_index;
        }
        self.count += 1;
        self.approx_bytes += added_bytes;
    }

    fn seek_first_ge(&self, key: &[u8], lsn: u64) -> usize {
        let mut current = 0usize;
        for level in (0..self.max_level).rev() {
            loop {
                let next = self.nodes[current].next[level];
                if next == NIL {
                    break;
                }
                let ord = cmp_key_lsn(
                    &self.nodes[next].key,
                    self.nodes[next].lsn,
                    key,
                    lsn,
                );
                if ord == Ordering::Less {
                    current = next;
                } else {
                    break;
                }
            }
        }
        self.nodes[current].next[0]
    }

    pub fn get(&self, key: &[u8]) -> Option<(u64, &Entry)> {
        self.get_at(key, u64::MAX)
    }

    pub fn get_at(&self, key: &[u8], snapshot_lsn: u64) -> Option<(u64, &Entry)> {
        let index = self.seek_first_ge(key, snapshot_lsn);
        if index != NIL && self.nodes[index].key.as_slice() == key {
            Some((self.nodes[index].lsn, &self.nodes[index].entry))
        } else {
            None
        }
    }

    pub fn iter_all(&self) -> SkipListIter<'_> {
        SkipListIter {
            list: self,
            current: self.nodes[0].next[0],
        }
    }

    pub fn iter_latest(&self) -> Vec<(&[u8], u64, &Entry)> {
        let mut out = Vec::new();
        let mut last_key: Option<&[u8]> = None;
        for (key, lsn, entry) in self.iter_all() {
            if last_key != Some(key) {
                out.push((key, lsn, entry));
                last_key = Some(key);
            }
        }
        out
    }

    pub fn range_live(&self, start: &[u8], end: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut out = Vec::new();
        let mut index = self.seek_first_ge(start, u64::MAX);
        let mut last_key: Option<&[u8]> = None;
        while index != NIL {
            let node = &self.nodes[index];
            if node.key.as_slice() >= end {
                break;
            }
            if last_key != Some(node.key.as_slice()) {
                last_key = Some(node.key.as_slice());
                if let Entry::Value(value) = &node.entry {
                    out.push((node.key.clone(), value.clone()));
                }
            }
            index = node.next[0];
        }
        out
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn approx_bytes(&self) -> usize {
        self.approx_bytes
    }

    pub fn max_level(&self) -> usize {
        self.max_level
    }
}

pub struct SkipListIter<'a> {
    list: &'a SkipList,
    current: usize,
}

impl<'a> Iterator for SkipListIter<'a> {
    type Item = (&'a [u8], u64, &'a Entry);

    fn next(&mut self) -> Option<Self::Item> {
        if self.current == NIL {
            return None;
        }
        let node = &self.list.nodes[self.current];
        self.current = node.next[0];
        Some((node.key.as_slice(), node.lsn, &node.entry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn ordered_insert_overwrite_and_snapshot_reads() {
        let mut list = SkipList::new(42);
        list.insert(b"b".to_vec(), 1, Entry::Value(b"v1".to_vec()));
        list.insert(b"a".to_vec(), 2, Entry::Value(b"a1".to_vec()));
        list.insert(b"b".to_vec(), 3, Entry::Value(b"v2".to_vec()));
        list.insert(b"b".to_vec(), 4, Entry::Tombstone);

        assert_eq!(list.get(b"a"), Some((2, &Entry::Value(b"a1".to_vec()))));
        assert_eq!(list.get(b"b"), Some((4, &Entry::Tombstone)));
        assert_eq!(list.get_at(b"b", 3), Some((3, &Entry::Value(b"v2".to_vec()))));
        assert_eq!(list.get_at(b"b", 2), Some((1, &Entry::Value(b"v1".to_vec()))));
        assert_eq!(list.get_at(b"b", 0), None);
        assert_eq!(list.get(b"missing"), None);
    }

    #[test]
    fn random_workload_matches_btreemap() {
        let mut rng = Pcg32::new(7, 99);
        let mut list = SkipList::new(7);
        let mut reference: BTreeMap<Vec<u8>, Option<Vec<u8>>> = BTreeMap::new();

        for lsn in 1..=2000u64 {
            let key = format!("k{:03}", rng.below(120)).into_bytes();
            if rng.below(4) == 0 {
                list.insert(key.clone(), lsn, Entry::Tombstone);
                reference.insert(key, None);
            } else {
                let value = format!("val-{}", lsn).into_bytes();
                list.insert(key.clone(), lsn, Entry::Value(value.clone()));
                reference.insert(key, Some(value));
            }
        }

        for (key, expected) in &reference {
            match (list.get(key), expected) {
                (Some((_, Entry::Value(v))), Some(ev)) => assert_eq!(v, ev),
                (Some((_, Entry::Tombstone)), None) => {}
                other => panic!("mismatch for {:?}: {:?}", key, other),
            }
        }

        let live_range = list.range_live(b"k020", b"k060");
        let expected_range: Vec<(Vec<u8>, Vec<u8>)> = reference
            .iter()
            .filter(|(k, _)| k.as_slice() >= b"k020" && k.as_slice() < b"k060")
            .filter_map(|(k, v)| v.as_ref().map(|val| (k.clone(), val.clone())))
            .collect();
        assert_eq!(live_range, expected_range);
        assert!(list.max_level() >= 2);
    }
}
