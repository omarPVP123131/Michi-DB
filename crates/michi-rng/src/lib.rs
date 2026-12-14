pub struct Pcg32 {
    state: u64,
    inc: u64,
}

impl Pcg32 {
    pub fn new(seed: u64, stream: u64) -> Self {
        let inc = (stream << 1) | 1;
        let mut rng = Self { state: 0, inc };
        rng.step();
        rng.state = rng.state.wrapping_add(seed);
        rng.step();
        rng
    }

    fn step(&mut self) -> u32 {
        let old = self.state;
        self.state = old
            .wrapping_mul(6364136223846793005)
            .wrapping_add(self.inc);
        let xorshifted = (((old >> 18) ^ old) >> 27) as u32;
        let rot = (old >> 59) as u32;
        xorshifted.rotate_right(rot)
    }

    pub fn next_u32(&mut self) -> u32 {
        self.step()
    }

    pub fn next_u64(&mut self) -> u64 {
        let hi = self.step() as u64;
        let lo = self.step() as u64;
        (hi << 32) | lo
    }

    pub fn below(&mut self, bound: u64) -> u64 {
        assert!(bound > 0);
        let threshold = bound.wrapping_neg() % bound;
        loop {
            let r = self.next_u64();
            if r >= threshold {
                return r % bound;
            }
        }
    }

    pub fn fork(&mut self, label: u64) -> Self {
        let mixed = self.next_u64() ^ label.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        Self::new(mixed, label)
    }
}

#[cfg(test)]
mod tests {
    use super::Pcg32;

    #[test]
    fn same_seed_same_stream() {
        let mut a = Pcg32::new(42, 1);
        let mut b = Pcg32::new(42, 1);
        for _ in 0..1000 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn different_seed_different_stream() {
        let mut a = Pcg32::new(42, 1);
        let mut b = Pcg32::new(43, 1);
        let va: Vec<u64> = (0..32).map(|_| a.next_u64()).collect();
        let vb: Vec<u64> = (0..32).map(|_| b.next_u64()).collect();
        assert_ne!(va, vb);
    }

    #[test]
    fn streams_are_independent() {
        let mut a = Pcg32::new(42, 1);
        let mut b = Pcg32::new(42, 2);
        assert_ne!(a.next_u64(), b.next_u64());
    }

    #[test]
    fn below_stays_in_range() {
        let mut r = Pcg32::new(7, 3);
        let mut buckets = [0u64; 8];
        for _ in 0..80_000 {
            let v = r.below(8);
            assert!(v < 8);
            buckets[v as usize] += 1;
        }
        for b in buckets {
            assert!(b > 8_000 && b < 12_000);
        }
    }

    #[test]
    fn fork_is_deterministic_and_independent() {
        let mut root = Pcg32::new(99, 0);
        let mut child_a = root.fork(1);
        let mut root2 = Pcg32::new(99, 0);
        let mut child_b = root2.fork(1);
        assert_eq!(child_a.next_u64(), child_b.next_u64());
        assert_ne!(child_a.next_u64(), root.next_u64());
    }

    #[test]
    fn next_u32_feeds_next_u64() {
        let mut a = Pcg32::new(11, 5);
        let mut b = Pcg32::new(11, 5);
        let hi = a.next_u32() as u64;
        let lo = a.next_u32() as u64;
        assert_eq!((hi << 32) | lo, b.next_u64());
    }
}
