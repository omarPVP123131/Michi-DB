const CRC32C_POLY: u32 = 0x82f6_3b78;

const fn make_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ CRC32C_POLY
            } else {
                c >> 1
            };
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

const CRC32C_TABLE: [u32; 256] = make_table();

pub fn crc32c(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        let index = ((crc ^ byte as u32) & 0xff) as usize;
        crc = CRC32C_TABLE[index] ^ (crc >> 8);
    }
    !crc
}

pub fn crc32c_bitwise(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ CRC32C_POLY
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

const P1: u64 = 11400714785074694791;
const P2: u64 = 14029467366897019727;
const P3: u64 = 1609587929392839161;
const P4: u64 = 9650029242287828579;
const P5: u64 = 2870177450012600261;

fn xx_round(acc: u64, input: u64) -> u64 {
    acc.wrapping_add(input.wrapping_mul(P2))
        .rotate_left(31)
        .wrapping_mul(P1)
}

fn xx_merge_round(acc: u64, value: u64) -> u64 {
    (acc ^ xx_round(0, value)).wrapping_mul(P1).wrapping_add(P4)
}

fn read_u64(data: &[u8], at: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&data[at..at + 8]);
    u64::from_le_bytes(bytes)
}

fn read_u32(data: &[u8], at: usize) -> u32 {
    let mut bytes = [0u8; 4];
    bytes.copy_from_slice(&data[at..at + 4]);
    u32::from_le_bytes(bytes)
}

pub fn xxhash64(data: &[u8], seed: u64) -> u64 {
    let length = data.len();
    let mut at = 0usize;
    let mut hash;

    if length >= 32 {
        let mut v1 = seed.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = seed.wrapping_add(P2);
        let mut v3 = seed;
        let mut v4 = seed.wrapping_sub(P1);
        while at + 32 <= length {
            v1 = xx_round(v1, read_u64(data, at));
            v2 = xx_round(v2, read_u64(data, at + 8));
            v3 = xx_round(v3, read_u64(data, at + 16));
            v4 = xx_round(v4, read_u64(data, at + 24));
            at += 32;
        }
        hash = v1
            .rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        hash = xx_merge_round(hash, v1);
        hash = xx_merge_round(hash, v2);
        hash = xx_merge_round(hash, v3);
        hash = xx_merge_round(hash, v4);
    } else {
        hash = seed.wrapping_add(P5);
    }

    hash = hash.wrapping_add(length as u64);

    while at + 8 <= length {
        let k = xx_round(0, read_u64(data, at));
        hash ^= k;
        hash = hash.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        at += 8;
    }
    if at + 4 <= length {
        hash ^= (read_u32(data, at) as u64).wrapping_mul(P1);
        hash = hash.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        at += 4;
    }
    while at < length {
        hash ^= (data[at] as u64).wrapping_mul(P5);
        hash = hash.rotate_left(11).wrapping_mul(P1);
        at += 1;
    }

    hash ^= hash >> 33;
    hash = hash.wrapping_mul(P2);
    hash ^= hash >> 29;
    hash = hash.wrapping_mul(P3);
    hash ^= hash >> 32;
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::varint::encode_u64;

    #[test]
    fn crc32c_known_vector() {
        assert_eq!(crc32c(b"123456789"), 0xe306_9283);
    }

    #[test]
    fn crc32c_table_matches_bitwise() {
        let data: Vec<u8> = (0..512u64).map(|i| (i.wrapping_mul(37) ^ (i >> 3)) as u8).collect();
        assert_eq!(crc32c(&data), crc32c_bitwise(&data));
        assert_eq!(crc32c(&[]), crc32c_bitwise(&[]));
    }

    #[test]
    fn crc32c_detects_single_bit_flip() {
        let mut data = b"michi-db".to_vec();
        let original = crc32c(&data);
        data[3] ^= 0x40;
        assert_ne!(crc32c(&data), original);
    }

    #[test]
    fn xxhash64_known_vectors() {
        assert_eq!(xxhash64(b"", 0), 0xef46_db37_51d8_e999);
        assert_eq!(xxhash64(b"a", 0), 0xd24e_c4f1_a98c_6e5b);
        assert_eq!(xxhash64(b"abc", 0), 0x44bc_2cf5_ad77_0999);
    }

    #[test]
    fn xxhash64_is_stable_across_lengths() {
        for length in 0..160 {
            let data: Vec<u8> = (0..length).map(|i| (i * 31 + 7) as u8).collect();
            let a = xxhash64(&data, 0);
            let b = xxhash64(&data, 0);
            assert_eq!(a, b, "length {}", length);
            assert_eq!(xxhash64(&data, 42), xxhash64(&data, 42));
        }
    }

    #[test]
    fn checksums_are_seedable_by_varint_encoding() {
        let mut data = Vec::new();
        for value in [1u64, 127, 128, 300, 16384, u64::MAX] {
            data.extend_from_slice(&encode_u64(value));
        }
        assert_eq!(crc32c(&data), crc32c_bitwise(&data));
        assert_eq!(xxhash64(&data, 0), xxhash64(&data, 0));
    }
}
