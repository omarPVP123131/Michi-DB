#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarintError {
    Truncated,
    Overflow,
}

pub fn encode_u64(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

pub fn decode_u64(data: &[u8]) -> Result<(u64, usize), VarintError> {
    let mut value = 0u64;
    let mut shift = 0u32;
    for (index, &byte) in data.iter().enumerate() {
        if shift >= 64 {
            return Err(VarintError::Overflow);
        }
        let payload = (byte & 0x7f) as u64;
        if shift == 63 && payload > 1 {
            return Err(VarintError::Overflow);
        }
        value |= payload << shift;
        if byte & 0x80 == 0 {
            return Ok((value, index + 1));
        }
        shift += 7;
    }
    Err(VarintError::Truncated)
}

pub fn encoded_len(value: u64) -> usize {
    encode_u64(value).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        assert_eq!(encode_u64(0), vec![0x00]);
        assert_eq!(encode_u64(1), vec![0x01]);
        assert_eq!(encode_u64(127), vec![0x7f]);
        assert_eq!(encode_u64(128), vec![0x80, 0x01]);
        assert_eq!(encode_u64(300), vec![0xac, 0x02]);
        assert_eq!(encode_u64(16_384), vec![0x80, 0x80, 0x01]);
        assert_eq!(encode_u64(u64::MAX).len(), 10);
    }

    #[test]
    fn roundtrip() {
        let mut value = 0u64;
        for _ in 0..2000 {
            let encoded = encode_u64(value);
            let (decoded, used) = decode_u64(&encoded).unwrap();
            assert_eq!(decoded, value);
            assert_eq!(used, encoded.len());
            assert_eq!(encoded_len(value), encoded.len());
            value = value
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
        }
        assert_eq!(decode_u64(&encode_u64(u64::MAX)).unwrap().0, u64::MAX);
    }

    #[test]
    fn truncated_input_is_rejected() {
        assert_eq!(decode_u64(&[]), Err(VarintError::Truncated));
        assert_eq!(decode_u64(&[0x80]), Err(VarintError::Truncated));
        assert_eq!(decode_u64(&[0x80, 0x80]), Err(VarintError::Truncated));
    }

    #[test]
    fn overflow_is_rejected() {
        let mut long = vec![0x80u8; 11];
        long.push(0x01);
        assert_eq!(decode_u64(&long), Err(VarintError::Overflow));
        let mut bad = vec![0x80u8; 9];
        bad.push(0x02);
        assert_eq!(decode_u64(&bad), Err(VarintError::Overflow));
    }

    #[test]
    fn trailing_bytes_are_ignored() {
        let mut data = encode_u64(42);
        let used = decode_u64(&data).unwrap().1;
        data.extend_from_slice(&[0xaa, 0xbb]);
        assert_eq!(decode_u64(&data).unwrap().1, used);
    }
}
