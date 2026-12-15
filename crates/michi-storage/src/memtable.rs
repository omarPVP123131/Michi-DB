use crate::skiplist::{Entry, SkipList};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemLookup {
    Found(Vec<u8>),
    Deleted,
    Missing,
}

pub struct MemTable {
    list: SkipList,
    max_lsn: u64,
}

impl MemTable {
    pub fn new(seed: u64) -> Self {
        Self {
            list: SkipList::new(seed),
            max_lsn: 0,
        }
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>, lsn: u64) {
        if lsn > self.max_lsn {
            self.max_lsn = lsn;
        }
        self.list.insert(key, lsn, Entry::Value(value));
    }

    pub fn delete(&mut self, key: Vec<u8>, lsn: u64) {
        if lsn > self.max_lsn {
            self.max_lsn = lsn;
        }
        self.list.insert(key, lsn, Entry::Tombstone);
    }

    pub fn get(&self, key: &[u8]) -> MemLookup {
        match self.list.get(key) {
            Some((_, Entry::Value(value))) => MemLookup::Found(value.clone()),
            Some((_, Entry::Tombstone)) => MemLookup::Deleted,
            None => MemLookup::Missing,
        }
    }

    pub fn get_at(&self, key: &[u8], snapshot_lsn: u64) -> MemLookup {
        match self.list.get_at(key, snapshot_lsn) {
            Some((_, Entry::Value(value))) => MemLookup::Found(value.clone()),
            Some((_, Entry::Tombstone)) => MemLookup::Deleted,
            None => MemLookup::Missing,
        }
    }

    pub fn live_entries(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut out = Vec::new();
        for (key, _lsn, entry) in self.list.iter_latest() {
            if let Entry::Value(value) = entry {
                out.push((key.to_vec(), value.clone()));
            }
        }
        out
    }

    pub fn all_latest(&self) -> Vec<(Vec<u8>, u64, Entry)> {
        self.list
            .iter_latest()
            .into_iter()
            .map(|(k, lsn, e)| (k.to_vec(), lsn, e.clone()))
            .collect()
    }

    pub fn range_live(&self, start: &[u8], end: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.list.range_live(start, end)
    }

    pub fn approx_bytes(&self) -> usize {
        self.list.approx_bytes()
    }

    pub fn entry_count(&self) -> usize {
        self.list.len()
    }

    pub fn live_key_count(&self) -> usize {
        self.live_entries().len()
    }

    pub fn max_lsn(&self) -> u64 {
        self.max_lsn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memtable_put_delete_and_live_scan() {
        let mut mem = MemTable::new(11);
        mem.put(b"k2".to_vec(), b"v2".to_vec(), 1);
        mem.put(b"k1".to_vec(), b"v1".to_vec(), 2);
        mem.delete(b"k2".to_vec(), 3);
        mem.put(b"k3".to_vec(), b"v3".to_vec(), 4);

        assert_eq!(mem.get(b"k1"), MemLookup::Found(b"v1".to_vec()));
        assert_eq!(mem.get(b"k2"), MemLookup::Deleted);
        assert_eq!(mem.get(b"k4"), MemLookup::Missing);
        assert_eq!(mem.get_at(b"k2", 1), MemLookup::Found(b"v2".to_vec()));
        assert_eq!(mem.max_lsn(), 4);
        assert_eq!(mem.entry_count(), 4);
        assert_eq!(
            mem.live_entries(),
            vec![
                (b"k1".to_vec(), b"v1".to_vec()),
                (b"k3".to_vec(), b"v3".to_vec()),
            ]
        );
    }
}
