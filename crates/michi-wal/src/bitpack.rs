fn mask_for(bits: u32) -> u32 {
    if bits == 32 {
        u32::MAX
    } else {
        (1u32 << bits) - 1
    }
}

fn scalar_pack(values: &[u32], bits: u32) -> Vec<u8> {
    let total_bits = values.len() * bits as usize;
    let mut out = vec![0u8; (total_bits + 7) / 8];
    let mut acc = 0u64;
    let mut acc_bits = 0u32;
    let mut index = 0usize;
    for &value in values {
        acc |= (value as u64) << acc_bits;
        acc_bits += bits;
        while acc_bits >= 8 {
            out[index] = acc as u8;
            index += 1;
            acc >>= 8;
            acc_bits -= 8;
        }
    }
    if acc_bits > 0 && index < out.len() {
        out[index] = acc as u8;
    }
    out
}

fn scalar_unpack(data: &[u8], count: usize, bits: u32) -> Vec<u32> {
    let mask = mask_for(bits) as u64;
    let mut out = Vec::with_capacity(count);
    let mut bit = 0usize;
    for _ in 0..count {
        let byte = bit / 8;
        let offset = (bit % 8) as u32;
        let mut acc = 0u64;
        let needed = ((offset + bits + 7) / 8) as usize;
        for lane in 0..needed {
            let value = data.get(byte + lane).copied().unwrap_or(0);
            acc |= (value as u64) << (8 * lane);
        }
        out.push(((acc >> offset) & mask) as u32);
        bit += bits as usize;
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn pack_bytes_sse2(values: &[u32; 16]) -> [u8; 16] {
    use std::arch::x86_64::*;
    let a = _mm_loadu_si128(values.as_ptr() as *const __m128i);
    let b = _mm_loadu_si128(values.as_ptr().add(4) as *const __m128i);
    let c = _mm_loadu_si128(values.as_ptr().add(8) as *const __m128i);
    let d = _mm_loadu_si128(values.as_ptr().add(12) as *const __m128i);
    let ab = _mm_packs_epi32(a, b);
    let cd = _mm_packs_epi32(c, d);
    let packed = _mm_packus_epi16(ab, cd);
    let mut out = [0u8; 16];
    _mm_storeu_si128(out.as_mut_ptr() as *mut __m128i, packed);
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn unpack_bytes_sse2(data: &[u8; 16]) -> [u32; 16] {
    use std::arch::x86_64::*;
    let vector = _mm_loadu_si128(data.as_ptr() as *const __m128i);
    let zero = _mm_setzero_si128();
    let lo16 = _mm_unpacklo_epi8(vector, zero);
    let hi16 = _mm_unpackhi_epi8(vector, zero);
    let a = _mm_unpacklo_epi16(lo16, zero);
    let b = _mm_unpackhi_epi16(lo16, zero);
    let c = _mm_unpacklo_epi16(hi16, zero);
    let d = _mm_unpackhi_epi16(hi16, zero);
    let mut out = [0u32; 16];
    _mm_storeu_si128(out.as_mut_ptr() as *mut __m128i, a);
    _mm_storeu_si128(out.as_mut_ptr().add(4) as *mut __m128i, b);
    _mm_storeu_si128(out.as_mut_ptr().add(8) as *mut __m128i, c);
    _mm_storeu_si128(out.as_mut_ptr().add(12) as *mut __m128i, d);
    out
}

#[cfg(target_arch = "x86_64")]
fn simd_pack(values: &[u32], out: &mut Vec<u8>, start: usize) -> usize {
    if !std::is_x86_feature_detected!("sse2") {
        return start;
    }
    let mut index = start;
    while index + 16 <= values.len() {
        let mut chunk = [0u32; 16];
        chunk.copy_from_slice(&values[index..index + 16]);
        out.extend_from_slice(&unsafe { pack_bytes_sse2(&chunk) });
        index += 16;
    }
    index
}

#[cfg(not(target_arch = "x86_64"))]
fn simd_pack(_values: &[u32], _out: &mut Vec<u8>, start: usize) -> usize {
    start
}

#[cfg(target_arch = "x86_64")]
fn simd_unpack(data: &[u8], out: &mut Vec<u32>, start: usize) -> usize {
    if !std::is_x86_feature_detected!("sse2") {
        return start;
    }
    let mut index = start;
    while index + 16 <= data.len() {
        let mut chunk = [0u8; 16];
        chunk.copy_from_slice(&data[index..index + 16]);
        out.extend_from_slice(&unsafe { unpack_bytes_sse2(&chunk) });
        index += 16;
    }
    index
}

#[cfg(not(target_arch = "x86_64"))]
fn simd_unpack(_data: &[u8], _out: &mut Vec<u32>, start: usize) -> usize {
    start
}

pub fn pack_bytes(values: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len());
    let index = simd_pack(values, &mut out, 0);
    for &value in &values[index..] {
        out.push((value & 0xff) as u8);
    }
    out
}

pub fn unpack_bytes(data: &[u8]) -> Vec<u32> {
    let mut out = Vec::with_capacity(data.len());
    let index = simd_unpack(data, &mut out, 0);
    for &byte in &data[index..] {
        out.push(byte as u32);
    }
    out
}

pub fn pack(values: &[u32], bits: u32) -> Vec<u8> {
    assert!((1..=32).contains(&bits), "bits must be in 1..=32");
    let mask = mask_for(bits);
    let masked: Vec<u32> = values.iter().map(|value| value & mask).collect();
    if bits == 8 {
        return pack_bytes(&masked);
    }
    scalar_pack(&masked, bits)
}

pub fn unpack(data: &[u8], count: usize, bits: u32) -> Vec<u32> {
    assert!((1..=32).contains(&bits), "bits must be in 1..=32");
    if bits == 8 {
        let mut out = unpack_bytes(data);
        out.truncate(count);
        return out;
    }
    scalar_unpack(data, count, bits)
}

pub fn simd_available() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("sse2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_for_every_width() {
        for bits in [1u32, 2, 3, 5, 7, 8, 12, 17, 24, 31, 32] {
            let mask = mask_for(bits);
            let values: Vec<u32> = (0..37u64)
                .map(|index| (index.wrapping_mul(2654435761) as u32) & mask)
                .collect();
            let packed = pack(&values, bits);
            assert_eq!(unpack(&packed, values.len(), bits), values, "bits={}", bits);
            assert_eq!(packed.len(), (values.len() * bits as usize + 7) / 8);
        }
    }

    #[test]
    fn simd_byte_path_matches_scalar_for_all_lengths() {
        for length in 0..40 {
            let values: Vec<u32> = (0..length)
                .map(|index| ((index * 37 + 11) % 256) as u32)
                .collect();
            let expected: Vec<u8> = values.iter().map(|value| (value & 0xff) as u8).collect();
            assert_eq!(pack_bytes(&values), expected, "length={}", length);
            assert_eq!(unpack_bytes(&expected), values, "length={}", length);
            assert_eq!(pack(&values, 8), expected, "length={}", length);
            assert_eq!(unpack(&expected, length, 8), values, "length={}", length);
        }
    }

    #[test]
    fn values_are_masked_to_requested_width() {
        let values = vec![u32::MAX, 0, 7, 8];
        assert_eq!(pack(&values, 3), vec![0xc7, 0x01]);
    }

    #[test]
    #[should_panic]
    fn zero_width_is_rejected() {
        pack(&[1], 0);
    }
}
