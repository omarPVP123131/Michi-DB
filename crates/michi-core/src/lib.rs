pub type NodeId = u64;
pub type Tick = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub from: NodeId,
    pub to: NodeId,
    pub at: Tick,
    pub payload: Vec<u8>,
}

pub struct Digest {
    state: u64,
}

impl Digest {
    pub fn new() -> Self {
        Self {
            state: 0xcbf2_9ce4_8422_2325,
        }
    }

    pub fn absorb_u8(&mut self, b: u8) {
        self.state ^= b as u64;
        self.state = self.state.wrapping_mul(0x100_0000_01b3);
    }

    pub fn absorb_u64(&mut self, v: u64) {
        for b in v.to_le_bytes() {
            self.absorb_u8(b);
        }
    }

    pub fn absorb_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.absorb_u8(b);
        }
    }

    pub fn absorb_tag(&mut self, tag: u8) {
        self.absorb_u8(tag);
    }

    pub fn finish(&self) -> u64 {
        self.state
    }
}

impl Default for Digest {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::Digest;

    #[test]
    fn digest_is_sensitive_to_byte_order() {
        let mut a = Digest::new();
        let mut b = Digest::new();
        a.absorb_bytes(&[1, 2]);
        b.absorb_bytes(&[2, 1]);
        assert_ne!(a.finish(), b.finish());
    }

    #[test]
    fn empty_digest_is_stable() {
        assert_eq!(Digest::new().finish(), Digest::default().finish());
    }
}
