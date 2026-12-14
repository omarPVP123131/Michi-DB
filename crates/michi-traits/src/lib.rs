pub use michi_core::{Delivery, NodeId, Tick};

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
}
