use michi_core::{Delivery, Digest, NodeId, Tick};
use michi_rng::Pcg32;
use michi_traits::{Clock, Network, SimClock, SimNetwork, SimStorage, Storage};

#[derive(Clone)]
pub enum EventKind {
    ClockAdvance { ticks: Tick },
    Send { from: NodeId, to: NodeId, payload: Vec<u8> },
    Deliver { at: Tick },
    Write { key: Vec<u8>, value: Vec<u8> },
    Read { key: Vec<u8> },
    Partition { a: NodeId, b: NodeId, until: Tick },
    Heal { a: NodeId, b: NodeId },
    Corrupt { key: Vec<u8>, bit: usize },
    Fsync,
}

#[derive(Clone)]
pub struct Event {
    pub at: Tick,
    pub seq: u64,
    pub kind: EventKind,
}

struct EventQueue {
    items: Vec<Event>,
}

impl EventQueue {
    fn new() -> Self {
        Self { items: Vec::new() }
    }

    fn less(a: &Event, b: &Event) -> bool {
        (a.at, a.seq) < (b.at, b.seq)
    }

    fn push(&mut self, ev: Event) {
        self.items.push(ev);
        let mut i = self.items.len() - 1;
        while i > 0 {
            let p = (i - 1) / 2;
            if Self::less(&self.items[i], &self.items[p]) {
                self.items.swap(i, p);
                i = p;
            } else {
                break;
            }
        }
    }

    fn pop(&mut self) -> Option<Event> {
        if self.items.is_empty() {
            return None;
        }
        let top = self.items.swap_remove(0);
        if !self.items.is_empty() {
            let mut i = 0;
            loop {
                let l = 2 * i + 1;
                let r = l + 1;
                let mut m = i;
                if l < self.items.len() && Self::less(&self.items[l], &self.items[m]) {
                    m = l;
                }
                if r < self.items.len() && Self::less(&self.items[r], &self.items[m]) {
                    m = r;
                }
                if m == i {
                    break;
                }
                self.items.swap(i, m);
                i = m;
            }
        }
        Some(top)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.items.len()
    }
}

pub struct Sim {
    pub clock: SimClock,
    pub network: SimNetwork,
    pub storage: SimStorage,
    rng: Pcg32,
    queue: EventQueue,
    seq: u64,
    digest: Digest,
    dropped: u64,
}

impl Sim {
    pub fn new(seed: u64) -> Self {
        Self {
            clock: SimClock::new(),
            network: SimNetwork::new(),
            storage: SimStorage::new(),
            rng: Pcg32::new(seed, 0x5349_4c4c_4152),
            queue: EventQueue::new(),
            seq: 0,
            digest: Digest::new(),
            dropped: 0,
        }
    }

    pub fn digest(&self) -> u64 {
        self.digest.finish()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    fn schedule_at(&mut self, at: Tick, kind: EventKind) {
        self.seq = self.seq.wrapping_add(1);
        self.queue.push(Event {
            at,
            seq: self.seq,
            kind,
        });
    }

    fn schedule(&mut self, delay: Tick, kind: EventKind) {
        let at = self.clock.now().wrapping_add(delay);
        self.schedule_at(at, kind);
    }

    fn key(&mut self, count: u64) -> Vec<u8> {
        let i = self.rng.below(count);
        format!("k{}", i).into_bytes()
    }

    fn generate(&mut self, nodes: NodeId) {
        let delay = self.rng.below(8);
        let choice = self.rng.below(8);
        let a = self.rng.below(nodes);
        let b = self.rng.below(nodes);
        let key = self.key(16);
        let word = self.rng.next_u64().to_le_bytes().to_vec();
        let ticks = 1 + self.rng.below(4);
        let until = self.clock.now().wrapping_add(4 + self.rng.below(8));
        let bit = self.rng.below(64) as usize;

        let kind = match choice {
            0 => EventKind::ClockAdvance { ticks },
            1 => EventKind::Send {
                from: a,
                to: b,
                payload: word.clone(),
            },
            2 => EventKind::Write {
                key: key.clone(),
                value: word.clone(),
            },
            3 => EventKind::Read { key: key.clone() },
            4 => EventKind::Partition { a, b, until },
            5 => EventKind::Heal { a, b },
            6 => EventKind::Corrupt { key: key.clone(), bit },
            _ => EventKind::Fsync,
        };
        self.schedule(delay, kind);
    }

    fn apply(&mut self, ev: Event) {
        self.digest.absorb_u64(ev.at);
        self.digest.absorb_u64(ev.seq);
        match ev.kind {
            EventKind::ClockAdvance { ticks } => {
                self.digest.absorb_tag(0);
                self.digest.absorb_u64(ticks);
                self.clock.advance(ticks);
            }
            EventKind::Send { from, to, payload } => {
                self.digest.absorb_tag(1);
                self.digest.absorb_u64(from);
                self.digest.absorb_u64(to);
                self.digest.absorb_bytes(&payload);
                if self.network.blocked(from, to, ev.at) {
                    self.digest.absorb_tag(0xff);
                    self.dropped = self.dropped.wrapping_add(1);
                } else {
                    let at = ev.at.wrapping_add(1 + self.rng.below(4));
                    self.network.send(Delivery {
                        from,
                        to,
                        at,
                        payload,
                    });
                    self.schedule_at(at, EventKind::Deliver { at });
                }
            }
            EventKind::Deliver { at } => {
                self.digest.absorb_tag(2);
                self.digest.absorb_u64(at);
                for d in self.network.recv(at) {
                    self.digest.absorb_u64(d.from);
                    self.digest.absorb_u64(d.to);
                    self.digest.absorb_bytes(&d.payload);
                }
            }
            EventKind::Write { key, value } => {
                self.digest.absorb_tag(3);
                self.digest.absorb_bytes(&key);
                self.digest.absorb_bytes(&value);
                self.storage.write(&key, &value);
            }
            EventKind::Read { key } => {
                self.digest.absorb_tag(4);
                self.digest.absorb_bytes(&key);
                match self.storage.read(&key) {
                    Some(v) => {
                        self.digest.absorb_u8(1);
                        self.digest.absorb_bytes(&v);
                    }
                    None => self.digest.absorb_u8(0),
                }
            }
            EventKind::Partition { a, b, until } => {
                self.digest.absorb_tag(5);
                self.digest.absorb_u64(a);
                self.digest.absorb_u64(b);
                self.digest.absorb_u64(until);
                self.network.partition(a, b, until);
            }
            EventKind::Heal { a, b } => {
                self.digest.absorb_tag(6);
                self.digest.absorb_u64(a);
                self.digest.absorb_u64(b);
                self.network.heal(a, b);
            }
            EventKind::Corrupt { key, bit } => {
                self.digest.absorb_tag(7);
                self.digest.absorb_bytes(&key);
                self.digest.absorb_u64(bit as u64);
                self.digest.absorb_u8(self.storage.corrupt(&key, bit) as u8);
            }
            EventKind::Fsync => {
                self.digest.absorb_tag(8);
                self.digest.absorb_u8(self.storage.fsync() as u8);
            }
        }
    }

    pub fn run(&mut self, steps: u64, nodes: NodeId) -> u64 {
        for _ in 0..steps {
            self.generate(nodes);
        }
        while let Some(ev) = self.queue.pop() {
            self.apply(ev);
        }
        self.digest.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, EventKind, EventQueue, Sim};

    fn event(at: u64, seq: u64) -> Event {
        Event {
            at,
            seq,
            kind: EventKind::Fsync,
        }
    }

    #[test]
    fn queue_orders_by_time_then_seq() {
        let mut q = EventQueue::new();
        q.push(event(5, 1));
        q.push(event(1, 9));
        q.push(event(1, 2));
        q.push(event(3, 0));
        q.push(event(1, 7));
        assert_eq!(q.len(), 5);
        let order: Vec<(u64, u64)> = (0..5)
            .map(|_| {
                let e = q.pop().unwrap();
                (e.at, e.seq)
            })
            .collect();
        assert_eq!(order, vec![(1, 2), (1, 7), (1, 9), (3, 0), (5, 1)]);
        assert_eq!(q.len(), 0);
    }

    #[test]
    fn same_seed_same_digest() {
        let mut a = Sim::new(42);
        let mut b = Sim::new(42);
        assert_eq!(a.run(2000, 3), b.run(2000, 3));
    }

    #[test]
    fn different_seed_different_digest() {
        let mut a = Sim::new(42);
        let mut b = Sim::new(43);
        assert_ne!(a.run(2000, 3), b.run(2000, 3));
    }

    #[test]
    fn digest_changes_with_steps() {
        let mut a = Sim::new(42);
        let mut b = Sim::new(42);
        assert_ne!(a.run(1000, 3), b.run(2000, 3));
    }

    #[test]
    fn all_deliveries_are_drained() {
        let mut sim = Sim::new(7);
        sim.run(3000, 4);
        assert_eq!(sim.network.pending(), 0);
    }
}
