use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoError {
    TooShort,
    UnknownKey(u32),
    AuthFailed,
}

fn read_u32_le(data: &[u8], at: usize) -> u32 {
    let mut b = [0u8; 4];
    b.copy_from_slice(&data[at..at + 4]);
    u32::from_le_bytes(b)
}

#[inline]
fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] ^= state[a];
    state[d] = state[d].rotate_left(16);

    state[c] = state[c].wrapping_add(state[d]);
    state[b] ^= state[c];
    state[b] = state[b].rotate_left(12);

    state[a] = state[a].wrapping_add(state[b]);
    state[d] ^= state[a];
    state[d] = state[d].rotate_left(8);

    state[c] = state[c].wrapping_add(state[d]);
    state[b] ^= state[c];
    state[b] = state[b].rotate_left(7);
}

pub fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let initial = [
        0x6170_7865,
        0x3320_646e,
        0x7962_2d32,
        0x6b20_6574,
        read_u32_le(key, 0),
        read_u32_le(key, 4),
        read_u32_le(key, 8),
        read_u32_le(key, 12),
        read_u32_le(key, 16),
        read_u32_le(key, 20),
        read_u32_le(key, 24),
        read_u32_le(key, 28),
        counter,
        read_u32_le(nonce, 0),
        read_u32_le(nonce, 4),
        read_u32_le(nonce, 8),
    ];
    let mut state = initial;
    for _ in 0..10 {
        quarter_round(&mut state, 0, 4, 8, 12);
        quarter_round(&mut state, 1, 5, 9, 13);
        quarter_round(&mut state, 2, 6, 10, 14);
        quarter_round(&mut state, 3, 7, 11, 15);
        quarter_round(&mut state, 0, 5, 10, 15);
        quarter_round(&mut state, 1, 6, 11, 12);
        quarter_round(&mut state, 2, 7, 8, 13);
        quarter_round(&mut state, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let word = state[i].wrapping_add(initial[i]).to_le_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&word);
    }
    out
}

pub fn chacha20_xor(key: &[u8; 32], counter: u32, nonce: &[u8; 12], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut blk_counter = counter;
    let mut offset = 0usize;
    while offset < input.len() {
        let keystream = chacha20_block(key, blk_counter, nonce);
        blk_counter = blk_counter.wrapping_add(1);
        let take = (input.len() - offset).min(64);
        for i in 0..take {
            out.push(input[offset + i] ^ keystream[i]);
        }
        offset += take;
    }
    out
}

pub fn poly1305_mac(key: &[u8; 32], msg: &[u8]) -> [u8; 16] {
    let r0 = (read_u32_le(key, 0) & 0x03ff_ffff) as u64;
    let r1 = ((read_u32_le(key, 3) >> 2) & 0x03ff_ff03) as u64;
    let r2 = ((read_u32_le(key, 6) >> 4) & 0x03ff_c0ff) as u64;
    let r3 = ((read_u32_le(key, 9) >> 6) & 0x03f0_3fff) as u64;
    let r4 = ((read_u32_le(key, 12) >> 8) & 0x000f_ffff) as u64;

    let s1 = r1 * 5;
    let s2 = r2 * 5;
    let s3 = r3 * 5;
    let s4 = r4 * 5;

    let mut h0 = 0u64;
    let mut h1 = 0u64;
    let mut h2 = 0u64;
    let mut h3 = 0u64;
    let mut h4 = 0u64;

    let mut pos = 0usize;
    while pos < msg.len() {
        let take = (msg.len() - pos).min(16);
        let mut block = [0u8; 16];
        block[..take].copy_from_slice(&msg[pos..pos + take]);
        let hibit = if take == 16 {
            1u64 << 24
        } else {
            block[take] = 1;
            0u64
        };
        pos += take;

        h0 += (read_u32_le(&block, 0) & 0x03ff_ffff) as u64;
        h1 += ((read_u32_le(&block, 3) >> 2) & 0x03ff_ffff) as u64;
        h2 += ((read_u32_le(&block, 6) >> 4) & 0x03ff_ffff) as u64;
        h3 += ((read_u32_le(&block, 9) >> 6) & 0x03ff_ffff) as u64;
        h4 += ((read_u32_le(&block, 12) >> 8) as u64) | hibit;

        let d0 = h0 * r0 + h1 * s4 + h2 * s3 + h3 * s2 + h4 * s1;
        let mut d1 = h0 * r1 + h1 * r0 + h2 * s4 + h3 * s3 + h4 * s2;
        let mut d2 = h0 * r2 + h1 * r1 + h2 * r0 + h3 * s4 + h4 * s3;
        let mut d3 = h0 * r3 + h1 * r2 + h2 * r1 + h3 * r0 + h4 * s4;
        let mut d4 = h0 * r4 + h1 * r3 + h2 * r2 + h3 * r1 + h4 * r0;

        let mut c = d0 >> 26;
        h0 = d0 & 0x03ff_ffff;
        d1 += c;
        c = d1 >> 26;
        h1 = d1 & 0x03ff_ffff;
        d2 += c;
        c = d2 >> 26;
        h2 = d2 & 0x03ff_ffff;
        d3 += c;
        c = d3 >> 26;
        h3 = d3 & 0x03ff_ffff;
        d4 += c;
        c = d4 >> 26;
        h4 = d4 & 0x03ff_ffff;
        h0 += c * 5;
        c = h0 >> 26;
        h0 &= 0x03ff_ffff;
        h1 += c;
    }

    let mut c = h1 >> 26;
    h1 &= 0x03ff_ffff;
    h2 += c;
    c = h2 >> 26;
    h2 &= 0x03ff_ffff;
    h3 += c;
    c = h3 >> 26;
    h3 &= 0x03ff_ffff;
    h4 += c;
    c = h4 >> 26;
    h4 &= 0x03ff_ffff;
    h0 += c * 5;
    c = h0 >> 26;
    h0 &= 0x03ff_ffff;
    h1 += c;

    let mut g0 = h0.wrapping_add(5);
    c = g0 >> 26;
    g0 &= 0x03ff_ffff;
    let mut g1 = h1.wrapping_add(c);
    c = g1 >> 26;
    g1 &= 0x03ff_ffff;
    let mut g2 = h2.wrapping_add(c);
    c = g2 >> 26;
    g2 &= 0x03ff_ffff;
    let mut g3 = h3.wrapping_add(c);
    c = g3 >> 26;
    g3 &= 0x03ff_ffff;
    let g4 = h4.wrapping_add(c).wrapping_sub(1 << 26);

    let mask = (g4 >> 63).wrapping_sub(1);
    let nmask = !mask;
    h0 = (h0 & nmask) | (g0 & mask);
    h1 = (h1 & nmask) | (g1 & mask);
    h2 = (h2 & nmask) | (g2 & mask);
    h3 = (h3 & nmask) | (g3 & mask);
    h4 = (h4 & nmask) | (g4 & mask);

    let f0 = ((h0) | (h1 << 26)) & 0xffff_ffff;
    let f1 = ((h1 >> 6) | (h2 << 20)) & 0xffff_ffff;
    let f2 = ((h2 >> 12) | (h3 << 14)) & 0xffff_ffff;
    let f3 = ((h3 >> 18) | (h4 << 8)) & 0xffff_ffff;

    let mut t0 = f0 + read_u32_le(key, 16) as u64;
    let mut t1 = f1 + read_u32_le(key, 20) as u64 + (t0 >> 32);
    let mut t2 = f2 + read_u32_le(key, 24) as u64 + (t1 >> 32);
    let t3 = f3 + read_u32_le(key, 28) as u64 + (t2 >> 32);
    t0 &= 0xffff_ffff;
    t1 &= 0xffff_ffff;
    t2 &= 0xffff_ffff;

    let mut tag = [0u8; 16];
    tag[0..4].copy_from_slice(&(t0 as u32).to_le_bytes());
    tag[4..8].copy_from_slice(&(t1 as u32).to_le_bytes());
    tag[8..12].copy_from_slice(&(t2 as u32).to_le_bytes());
    tag[12..16].copy_from_slice(&(t3 as u32).to_le_bytes());
    tag
}

fn poly1305_key_gen(key: &[u8; 32], nonce: &[u8; 12]) -> [u8; 32] {
    let block = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&block[..32]);
    otk
}

fn build_mac_data(aad: &[u8], ciphertext: &[u8]) -> Vec<u8> {
    let pad_aad = (16 - (aad.len() % 16)) % 16;
    let pad_ct = (16 - (ciphertext.len() % 16)) % 16;
    let mut mac_data =
        Vec::with_capacity(aad.len() + pad_aad + ciphertext.len() + pad_ct + 16);
    mac_data.extend_from_slice(aad);
    mac_data.extend(std::iter::repeat(0u8).take(pad_aad));
    mac_data.extend_from_slice(ciphertext);
    mac_data.extend(std::iter::repeat(0u8).take(pad_ct));
    mac_data.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    mac_data.extend_from_slice(&(ciphertext.len() as u64).to_le_bytes());
    mac_data
}

fn ct_eq_16(a: &[u8; 16], b: &[u8; 16]) -> bool {
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

pub fn aead_seal(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> (Vec<u8>, [u8; 16]) {
    let otk = poly1305_key_gen(key, nonce);
    let ciphertext = chacha20_xor(key, 1, nonce, plaintext);
    let mac_data = build_mac_data(aad, &ciphertext);
    let tag = poly1305_mac(&otk, &mac_data);
    (ciphertext, tag)
}

pub fn aead_open(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    ciphertext: &[u8],
    tag: &[u8; 16],
) -> Result<Vec<u8>, CryptoError> {
    let otk = poly1305_key_gen(key, nonce);
    let mac_data = build_mac_data(aad, ciphertext);
    let expected = poly1305_mac(&otk, &mac_data);
    if !ct_eq_16(&expected, tag) {
        return Err(CryptoError::AuthFailed);
    }
    Ok(chacha20_xor(key, 1, nonce, ciphertext))
}

#[derive(Clone, Debug)]
pub struct KeyRing {
    active_id: u32,
    keys: BTreeMap<u32, [u8; 32]>,
    nonce_counter: u64,
    rotations: u64,
}

impl KeyRing {
    pub fn new(initial_key: [u8; 32]) -> Self {
        let mut keys = BTreeMap::new();
        keys.insert(1, initial_key);
        Self {
            active_id: 1,
            keys,
            nonce_counter: 1,
            rotations: 0,
        }
    }

    pub fn active_key_id(&self) -> u32 {
        self.active_id
    }

    pub fn rotations(&self) -> u64 {
        self.rotations
    }

    pub fn rotate(&mut self, next_key: [u8; 32]) -> u32 {
        let prev_id = self.active_id;
        let new_id = prev_id.wrapping_add(1);
        self.keys.insert(new_id, next_key);
        self.active_id = new_id;
        self.rotations += 1;
        let keep_floor = prev_id;
        self.keys.retain(|&id, _| id >= keep_floor);
        new_id
    }

    pub fn seal(&mut self, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let key_id = self.active_id;
        let key = self.keys[&key_id];
        let mut nonce = [0u8; 12];
        nonce[0..4].copy_from_slice(&key_id.to_le_bytes());
        nonce[4..12].copy_from_slice(&self.nonce_counter.to_le_bytes());
        self.nonce_counter = self.nonce_counter.wrapping_add(1);

        let (ct, tag) = aead_seal(&key, &nonce, aad, plaintext);
        let mut out = Vec::with_capacity(4 + 12 + ct.len() + 16);
        out.extend_from_slice(&key_id.to_le_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out.extend_from_slice(&tag);
        out
    }

    pub fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if sealed.len() < 32 {
            return Err(CryptoError::TooShort);
        }
        let key_id = read_u32_le(sealed, 0);
        let key = self.keys.get(&key_id).ok_or(CryptoError::UnknownKey(key_id))?;
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&sealed[4..16]);
        let ct = &sealed[16..sealed.len() - 16];
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&sealed[sealed.len() - 16..]);
        aead_open(key, &nonce, aad, ct, &tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_hex(s: &str) -> Vec<u8> {
        let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        let mut out = Vec::with_capacity(clean.len() / 2);
        let bytes = clean.as_bytes();
        let mut i = 0;
        while i + 1 < bytes.len() {
            let h = u8::from_str_radix(std::str::from_utf8(&bytes[i..i + 2]).unwrap(), 16).unwrap();
            out.push(h);
            i += 2;
        }
        out
    }

    #[test]
    fn rfc8439_poly1305_test_vector() {
        let key_vec = from_hex(
            "85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b",
        );
        let mut key = [0u8; 32];
        key.copy_from_slice(&key_vec);
        let tag = poly1305_mac(&key, b"Cryptographic Forum Research Group");
        let expected = from_hex("a8061dc1305136c6c22b8baf0c0127a9");
        assert_eq!(tag.as_slice(), expected.as_slice());
    }

    #[test]
    fn rfc8439_aead_sunscreen_vector_and_tamper_rejection() {
        let key_v = from_hex(
            "808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f",
        );
        let mut key = [0u8; 32];
        key.copy_from_slice(&key_v);
        let nonce_v = from_hex("070000004041424344454647");
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&nonce_v);
        let aad = from_hex("50515253c0c1c2c3c4c5c6c7");
        let pt = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";

        let (ct, tag) = aead_seal(&key, &nonce, &aad, pt);
        let expected_ct = from_hex(
            "d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d6\
             3dbea45e8ca9671282fafb69da92728b1a71de0a9e060b2905d6a5b67ecd3b36\
             92ddbd7f2d778b8c9803aee328091b58fab324e4fad675945585808b4831d7bc\
             3ff4def08e4b7a9de576d26586cec64b6116",
        );
        let expected_tag = from_hex("1ae10b594f09e26a7e902ecbd0600691");
        assert_eq!(ct, expected_ct);
        assert_eq!(tag.as_slice(), expected_tag.as_slice());

        assert_eq!(aead_open(&key, &nonce, &aad, &ct, &tag).unwrap(), pt);

        let mut bad_ct = ct.clone();
        bad_ct[5] ^= 0x01;
        assert_eq!(
            aead_open(&key, &nonce, &aad, &bad_ct, &tag),
            Err(CryptoError::AuthFailed)
        );

        let mut bad_aad = aad.clone();
        bad_aad[0] ^= 0x80;
        assert_eq!(
            aead_open(&key, &nonce, &bad_aad, &ct, &tag),
            Err(CryptoError::AuthFailed)
        );
    }

    #[test]
    fn keyring_rotation_accepts_previous_and_active_keys() {
        let mut ring = KeyRing::new([0x11; 32]);
        let msg1 = ring.seal(b"hdr", b"before-rotation");
        let new_id = ring.rotate([0x22; 32]);
        assert_eq!(new_id, 2);
        let msg2 = ring.seal(b"hdr", b"after-rotation");
        assert_eq!(ring.open(b"hdr", &msg1).unwrap(), b"before-rotation");
        assert_eq!(ring.open(b"hdr", &msg2).unwrap(), b"after-rotation");
        ring.rotate([0x33; 32]);
        assert_eq!(ring.open(b"hdr", &msg1), Err(CryptoError::UnknownKey(1)));
        assert_eq!(ring.open(b"hdr", &msg2).unwrap(), b"after-rotation");
    }
}
