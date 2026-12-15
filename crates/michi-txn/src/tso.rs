use std::sync::atomic::{AtomicU64, Ordering};

pub type Timestamp = u64;

pub struct Tso {
    next_ts: AtomicU64,
}

impl Tso {
    pub fn new(initial: Timestamp) -> Self {
        Self {
            next_ts: AtomicU64::new(initial.max(1)),
        }
    }

    pub fn next(&self) -> Timestamp {
        self.next_ts.fetch_add(1, Ordering::SeqCst)
    }

    pub fn current(&self) -> Timestamp {
        self.next_ts.load(Ordering::SeqCst).saturating_sub(1)
    }

    pub fn advance_to(&self, min_next: Timestamp) {
        let target = min_next.max(1);
        self.next_ts.fetch_max(target, Ordering::SeqCst);
    }
}

impl Default for Tso {
    fn default() -> Self {
        Self::new(1)
    }
}

#[cfg(test)]
mod tests {
    use super::Tso;
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn strictly_monotonic_across_threads() {
        let tso = Arc::new(Tso::new(1));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let t = Arc::clone(&tso);
            handles.push(thread::spawn(move || {
                let mut local = Vec::with_capacity(500);
                let mut prev = 0u64;
                for _ in 0..500 {
                    let ts = t.next();
                    assert!(ts > prev);
                    prev = ts;
                    local.push(ts);
                }
                local
            }));
        }
        let mut all = BTreeSet::new();
        for h in handles {
            for ts in h.join().unwrap() {
                assert!(all.insert(ts));
            }
        }
        assert_eq!(all.len(), 4000);
        assert_eq!(*all.iter().next().unwrap(), 1);
        assert_eq!(*all.iter().next_back().unwrap(), 4000);
        assert_eq!(tso.current(), 4000);
    }

    #[test]
    fn advance_to_moves_oracle_forward_monotonically() {
        let tso = Tso::new(1);
        assert_eq!(tso.next(), 1);
        tso.advance_to(100);
        assert_eq!(tso.next(), 100);
        tso.advance_to(50);
        assert_eq!(tso.next(), 101);
    }
}
