use michi_wal::xxhash64;

const SEED_A: u64 = 0;
const SEED_B: u64 = 0x9e37_79b9_7f4a_7c15;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BloomFilter {
    bits: Vec<u8>,
    num_bits: u32,
    k: u8,
}

impl BloomFilter {
    pub fn new(expected_keys: usize, bits_per_key: usize) -> Self {
        let bpk = bits_per_key.max(4);
        let raw_bits = expected_keys.max(1).saturating_mul(bpk).max(64);
        let num_bytes = (raw_bits + 7) / 8;
        let num_bits = (num_bytes * 8) as u32;
        let k = (((bpk as f64) * 0.693147).round() as u8).clamp(1, 30);
        Self {
            bits: vec![0u8; num_bytes],
            num_bits,
            k,
        }
    }

    fn hashes(key: &[u8]) -> (u64, u64) {
        let h1 = xxhash64(key, SEED_A);
        let h2 = xxhash64(key, SEED_B) | 1;
        (h1, h2)
    }

    pub fn insert(&mut self, key: &[u8]) {
        let (h1, h2) = Self::hashes(key);
        let m = self.num_bits as u64;
        for i in 0..(self.k as u64) {
            let bit = (h1.wrapping_add(i.wrapping_mul(h2)) % m) as usize;
            self.bits[bit / 8] |= 1u8 << (bit % 8);
        }
    }

    pub fn may_contain(&self, key: &[u8]) -> bool {
        if self.num_bits == 0 {
            return false;
        }
        let (h1, h2) = Self::hashes(key);
        let m = self.num_bits as u64;
        for i in 0..(self.k as u64) {
            let bit = (h1.wrapping_add(i.wrapping_mul(h2)) % m) as usize;
            if (self.bits[bit / 8] & (1u8 << (bit % 8))) == 0 {
                return false;
            }
        }
        true
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(5 + self.bits.len());
        out.extend_from_slice(&self.num_bits.to_le_bytes());
        out.push(self.k);
        out.extend_from_slice(&self.bits);
        out
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < 5 {
            return None;
        }
        let mut nb = [0u8; 4];
        nb.copy_from_slice(&data[0..4]);
        let num_bits = u32::from_le_bytes(nb);
        let k = data[4];
        if k == 0 || num_bits == 0 {
            return None;
        }
        let expected_bytes = ((num_bits as usize) + 7) / 8;
        if data.len() != 5 + expected_bytes {
            return None;
        }
        Some(Self {
            bits: data[5..].to_vec(),
            num_bits,
            k,
        })
    }

    pub fn num_bits(&self) -> u32 {
        self.num_bits
    }

    pub fn k(&self) -> u8 {
        self.k
    }
}

#[cfg(test)]
mod tests {
    use super::BloomFilter;

    #[test]
    fn zero_false_negatives_and_low_false_positives() {
        let mut bf = BloomFilter::new(1000, 10);
        for i in 0..1000u64 {
            let key = format!("present-{:04}", i);
            bf.insert(key.as_bytes());
        }
        for i in 0..1000u64 {
            let key = format!("present-{:04}", i);
            assert!(bf.may_contain(key.as_bytes()));
        }

        let mut false_positives = 0usize;
        for i in 0..2000u64 {
            let key = format!("absent-{:04}", i);
            if bf.may_contain(key.as_bytes()) {
                false_positives += 1;
            }
        }
        assert!(
            false_positives < 60,
            "too many false positives: {}",
            false_positives
        );
    }

    #[test]
    fn encode_decode_roundtrip() {
        let mut bf = BloomFilter::new(64, 10);
        bf.insert(b"alpha");
        bf.insert(b"beta");
        let raw = bf.encode();
        let decoded = BloomFilter::decode(&raw).unwrap();
        assert_eq!(decoded, bf);
        assert!(decoded.may_contain(b"alpha"));
        assert!(decoded.may_contain(b"beta"));
        assert!(BloomFilter::decode(&raw[..raw.len() - 1]).is_none());
    }
}
