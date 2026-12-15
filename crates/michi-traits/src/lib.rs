use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub use michi_core::{Delivery, NodeId, Tick};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsensusRole {
    Follower,
    Candidate,
    Leader,
}

pub trait Consensus {
    fn node_id(&self) -> NodeId;
    fn role(&self) -> ConsensusRole;
    fn term(&self) -> u64;
    fn commit_index(&self) -> u64;
    fn tick(&mut self, now: Tick) -> Vec<Delivery>;
    fn receive(&mut self, msg: Delivery, now: Tick) -> Vec<Delivery>;
    fn propose(&mut self, payload: Vec<u8>) -> Option<u64>;
}

pub trait Clock {
    fn now(&self) -> Tick;
    fn advance(&mut self, ticks: Tick);
}

pub trait Network {
    fn send(&mut self, d: Delivery);
    fn recv(&mut self, at: Tick) -> Vec<Delivery>;
    fn partition(&mut self, a: NodeId, b: NodeId, until: Tick);
    fn heal(&mut self, a: NodeId, b: NodeId);
    fn blocked(&self, a: NodeId, b: NodeId, at: Tick) -> bool;
}

pub trait Storage {
    fn write(&mut self, key: &[u8], value: &[u8]) -> bool;
    fn read(&self, key: &[u8]) -> Option<Vec<u8>>;
    fn corrupt(&mut self, key: &[u8], bit: usize) -> bool;
    fn fsync(&mut self) -> bool;
}

pub struct SimClock {
    now: Tick,
}

impl SimClock {
    pub fn new() -> Self {
        Self { now: 0 }
    }
}

impl Default for SimClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SimClock {
    fn now(&self) -> Tick {
        self.now
    }

    fn advance(&mut self, ticks: Tick) {
        self.now = self.now.wrapping_add(ticks);
    }
}

pub struct SimNetwork {
    inflight: Vec<Delivery>,
    partitions: Vec<(NodeId, NodeId, Tick)>,
}

impl SimNetwork {
    pub fn new() -> Self {
        Self {
            inflight: Vec::new(),
            partitions: Vec::new(),
        }
    }

    pub fn pending(&self) -> usize {
        self.inflight.len()
    }
}

impl Default for SimNetwork {
    fn default() -> Self {
        Self::new()
    }
}

impl Network for SimNetwork {
    fn send(&mut self, d: Delivery) {
        self.inflight.push(d);
    }

    fn recv(&mut self, at: Tick) -> Vec<Delivery> {
        let mut ready = Vec::new();
        let mut rest = Vec::new();
        for d in self.inflight.drain(..) {
            if d.at <= at {
                ready.push(d);
            } else {
                rest.push(d);
            }
        }
        self.inflight = rest;
        ready
    }

    fn partition(&mut self, a: NodeId, b: NodeId, until: Tick) {
        self.partitions
            .retain(|&(x, y, _)| !((x == a && y == b) || (x == b && y == a)));
        self.partitions.push((a, b, until));
    }

    fn heal(&mut self, a: NodeId, b: NodeId) {
        self.partitions
            .retain(|&(x, y, _)| !((x == a && y == b) || (x == b && y == a)));
    }

    fn blocked(&self, a: NodeId, b: NodeId, at: Tick) -> bool {
        self.partitions.iter().any(|&(x, y, until)| {
            at < until && ((x == a && y == b) || (x == b && y == a))
        })
    }
}

pub struct SimStorage {
    pages: Vec<(Vec<u8>, Vec<u8>)>,
    synced: bool,
}

impl SimStorage {
    pub fn new() -> Self {
        Self {
            pages: Vec::new(),
            synced: false,
        }
    }

    pub fn is_synced(&self) -> bool {
        self.synced
    }
}

impl Default for SimStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl Storage for SimStorage {
    fn write(&mut self, key: &[u8], value: &[u8]) -> bool {
        self.synced = false;
        for (k, v) in self.pages.iter_mut() {
            if k.as_slice() == key {
                *v = value.to_vec();
                return true;
            }
        }
        self.pages.push((key.to_vec(), value.to_vec()));
        true
    }

    fn read(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.pages
            .iter()
            .find(|(k, _)| k.as_slice() == key)
            .map(|(_, v)| v.clone())
    }

    fn corrupt(&mut self, key: &[u8], bit: usize) -> bool {
        match self.pages.iter_mut().find(|(k, _)| k.as_slice() == key) {
            Some((_, v)) if !v.is_empty() => {
                let byte = (bit / 8) % v.len();
                v[byte] ^= 1u8 << (bit % 8);
                true
            }
            _ => false,
        }
    }

    fn fsync(&mut self) -> bool {
        self.synced = true;
        true
    }
}

pub struct RealClock {
    origin: Instant,
    offset: Tick,
}

impl RealClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            offset: 0,
        }
    }
}

impl Default for RealClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for RealClock {
    fn now(&self) -> Tick {
        self.offset
            .wrapping_add(self.origin.elapsed().as_millis() as u64)
    }

    fn advance(&mut self, ticks: Tick) {
        self.offset = self.offset.wrapping_add(ticks);
    }
}

fn hex_key(key: &[u8]) -> String {
    let mut out = String::with_capacity(key.len() * 2 + 4);
    out.push_str("key_");
    for &b in key {
        out.push_str(&format!("{:02x}", b));
    }
    out
}

pub struct RealStorage {
    dir: PathBuf,
    dirty: Vec<PathBuf>,
}

impl RealStorage {
    pub fn open(dir: &Path) -> Result<Self, std::io::Error> {
        fs::create_dir_all(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            dirty: Vec::new(),
        })
    }

    fn key_path(&self, key: &[u8]) -> PathBuf {
        self.dir.join(hex_key(key))
    }
}

impl Storage for RealStorage {
    fn write(&mut self, key: &[u8], value: &[u8]) -> bool {
        let path = self.key_path(key);
        match OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
        {
            Ok(mut file) => {
                if file.write_all(value).is_ok() {
                    self.dirty.push(path);
                    true
                } else {
                    false
                }
            }
            Err(_) => false,
        }
    }

    fn read(&self, key: &[u8]) -> Option<Vec<u8>> {
        fs::read(self.key_path(key)).ok()
    }

    fn corrupt(&mut self, key: &[u8], bit: usize) -> bool {
        let path = self.key_path(key);
        let mut data = match fs::read(&path) {
            Ok(d) if !d.is_empty() => d,
            _ => return false,
        };
        let byte = (bit / 8) % data.len();
        data[byte] ^= 1u8 << (bit % 8);
        fs::write(&path, &data).is_ok()
    }

    fn fsync(&mut self) -> bool {
        let mut ok = true;
        for path in self.dirty.drain(..) {
            if let Ok(file) = OpenOptions::new().read(true).open(&path) {
                if file.sync_all().is_err() {
                    ok = false;
                }
            } else {
                ok = false;
            }
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::{Clock, Delivery, Network, SimClock, SimNetwork, SimStorage, Storage};

    #[test]
    fn clock_advances_monotonically() {
        let mut c = SimClock::new();
        assert_eq!(c.now(), 0);
        c.advance(3);
        c.advance(5);
        assert_eq!(c.now(), 8);
    }

    #[test]
    fn network_partition_blocks_and_heals() {
        let mut n = SimNetwork::new();
        n.partition(1, 2, 10);
        assert!(n.blocked(1, 2, 5));
        assert!(n.blocked(2, 1, 5));
        assert!(!n.blocked(1, 2, 10));
        assert!(!n.blocked(1, 3, 5));
        n.heal(1, 2);
        assert!(!n.blocked(1, 2, 5));
    }

    #[test]
    fn network_delivers_only_when_due() {
        let mut n = SimNetwork::new();
        n.send(Delivery {
            from: 1,
            to: 2,
            at: 5,
            payload: vec![1, 2, 3],
        });
        assert_eq!(n.recv(4).len(), 0);
        assert_eq!(n.pending(), 1);
        assert_eq!(n.recv(5).len(), 1);
        assert_eq!(n.pending(), 0);
    }

    #[test]
    fn storage_write_read_corrupt_and_fsync() {
        let mut s = SimStorage::new();
        assert!(s.write(b"k", &[0b0000_0000]));
        assert_eq!(s.read(b"k"), Some(vec![0]));
        assert!(!s.is_synced());
        assert!(s.fsync());
        assert!(s.is_synced());
        assert!(s.corrupt(b"k", 0));
        assert_eq!(s.read(b"k"), Some(vec![1]));
        assert!(s.write(b"k", &[9]));
        assert!(!s.is_synced());
        assert_eq!(s.read(b"missing"), None);
        assert!(!s.corrupt(b"missing", 0));
    }

    #[test]
    fn real_clock_and_real_storage_implement_traits() {
        let mut clock = super::RealClock::new();
        let t0 = clock.now();
        clock.advance(5);
        assert!(clock.now() >= t0 + 5);

        let dir = std::path::PathBuf::from(format!(
            "/tmp/michi-traits-real-storage-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = super::RealStorage::open(&dir).unwrap();
        assert!(st.write(b"alpha", &[0x00, 0x0f]));
        assert!(st.fsync());
        assert_eq!(st.read(b"alpha"), Some(vec![0x00, 0x0f]));
        assert!(st.corrupt(b"alpha", 0));
        assert_eq!(st.read(b"alpha"), Some(vec![0x01, 0x0f]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
