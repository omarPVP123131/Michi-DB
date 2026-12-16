use std::collections::BTreeMap;

const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
    0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
    0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
    0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
    0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
    0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
    0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
    0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
    0xc671_78f2,
];

const SHA256_H0: [u32; 8] = [
    0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab,
    0x5be0_cd19,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut state = SHA256_H0;
    let bit_len = (data.len() as u64).wrapping_mul(8);

    let full_blocks = data.len() / 64;
    for blk_idx in 0..full_blocks {
        sha256_compress(&mut state, &data[blk_idx * 64..(blk_idx + 1) * 64]);
    }

    let rem = &data[full_blocks * 64..];
    let mut pad = [0u8; 128];
    pad[..rem.len()].copy_from_slice(rem);
    pad[rem.len()] = 0x80;
    let pad_len = if rem.len() < 56 { 64 } else { 128 };
    pad[pad_len - 8..pad_len].copy_from_slice(&bit_len.to_be_bytes());
    sha256_compress(&mut state, &pad[0..64]);
    if pad_len == 128 {
        sha256_compress(&mut state, &pad[64..128]);
    }

    let mut out = [0u8; 32];
    for (i, &word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn sha256_compress(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        let mut b = [0u8; 4];
        b.copy_from_slice(&block[i * 4..i * 4 + 4]);
        w[i] = u32::from_be_bytes(b);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let mut a = state[0];
    let mut b = state[1];
    let mut c = state[2];
    let mut d = state[3];
    let mut e = state[4];
    let mut f = state[5];
    let mut g = state[6];
    let mut h = state[7];

    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

pub fn hex_digest(digest: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for &b in digest {
        s.push_str(&format!("{:02x}", b));
    }
    s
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

fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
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

fn chacha20_xor(key: &[u8; 32], counter: u32, nonce: &[u8; 12], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut blk_counter = counter;
    let mut offset = 0usize;
    while offset < input.len() {
        let ks = chacha20_block(key, blk_counter, nonce);
        blk_counter = blk_counter.wrapping_add(1);
        let take = (input.len() - offset).min(64);
        for i in 0..take {
            out.push(input[offset + i] ^ ks[i]);
        }
        offset += take;
    }
    out
}

fn poly1305_mac(key: &[u8; 32], msg: &[u8]) -> [u8; 16] {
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

        let d0 = (h0 as u128) * (r0 as u128)
            + (h1 as u128) * (s4 as u128)
            + (h2 as u128) * (s3 as u128)
            + (h3 as u128) * (s2 as u128)
            + (h4 as u128) * (s1 as u128);
        let mut d1 = (h0 as u128) * (r1 as u128)
            + (h1 as u128) * (r0 as u128)
            + (h2 as u128) * (s4 as u128)
            + (h3 as u128) * (s3 as u128)
            + (h4 as u128) * (s2 as u128);
        let mut d2 = (h0 as u128) * (r2 as u128)
            + (h1 as u128) * (r1 as u128)
            + (h2 as u128) * (r0 as u128)
            + (h3 as u128) * (s4 as u128)
            + (h4 as u128) * (s3 as u128);
        let mut d3 = (h0 as u128) * (r3 as u128)
            + (h1 as u128) * (r2 as u128)
            + (h2 as u128) * (r1 as u128)
            + (h3 as u128) * (r0 as u128)
            + (h4 as u128) * (s4 as u128);
        let mut d4 = (h0 as u128) * (r4 as u128)
            + (h1 as u128) * (r3 as u128)
            + (h2 as u128) * (r2 as u128)
            + (h3 as u128) * (r1 as u128)
            + (h4 as u128) * (r0 as u128);

        let mut c = (d0 >> 26) as u64;
        h0 = (d0 as u64) & 0x03ff_ffff;
        d1 += c as u128;
        c = (d1 >> 26) as u64;
        h1 = (d1 as u64) & 0x03ff_ffff;
        d2 += c as u128;
        c = (d2 >> 26) as u64;
        h2 = (d2 as u64) & 0x03ff_ffff;
        d3 += c as u128;
        c = (d3 >> 26) as u64;
        h3 = (d3 as u64) & 0x03ff_ffff;
        d4 += c as u128;
        c = (d4 >> 26) as u64;
        h4 = (d4 as u64) & 0x03ff_ffff;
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
    g0 &= mask;
    g1 &= mask;
    g2 &= mask;
    g3 &= mask;
    let g4_m = g4 & mask;
    let nmask = !mask;
    h0 = (h0 & nmask) | g0;
    h1 = (h1 & nmask) | g1;
    h2 = (h2 & nmask) | g2;
    h3 = (h3 & nmask) | g3;
    h4 = (h4 & nmask) | g4_m;

    let f0 = ((h0 | (h1 << 26)) & 0xffff_ffff) as u64 + read_u32_le(key, 16) as u64;
    let f1 = (((h1 >> 6) | (h2 << 20)) & 0xffff_ffff) as u64
        + read_u32_le(key, 20) as u64
        + (f0 >> 32);
    let f2 = (((h2 >> 12) | (h3 << 14)) & 0xffff_ffff) as u64
        + read_u32_le(key, 24) as u64
        + (f1 >> 32);
    let f3 = (((h3 >> 18) | (h4 << 8)) & 0xffff_ffff) as u64
        + read_u32_le(key, 28) as u64
        + (f2 >> 32);

    let mut tag = [0u8; 16];
    tag[0..4].copy_from_slice(&(f0 as u32).to_le_bytes());
    tag[4..8].copy_from_slice(&(f1 as u32).to_le_bytes());
    tag[8..12].copy_from_slice(&(f2 as u32).to_le_bytes());
    tag[12..16].copy_from_slice(&(f3 as u32).to_le_bytes());
    tag
}

fn poly1305_aead_tag(otk: &[u8; 32], aad: &[u8], ct: &[u8]) -> [u8; 16] {
    let mut mac_data = Vec::with_capacity(aad.len() + ct.len() + 48);
    mac_data.extend_from_slice(aad);
    let aad_pad = (16 - (aad.len() % 16)) % 16;
    mac_data.extend_from_slice(&vec![0u8; aad_pad]);
    mac_data.extend_from_slice(ct);
    let ct_pad = (16 - (ct.len() % 16)) % 16;
    mac_data.extend_from_slice(&vec![0u8; ct_pad]);
    mac_data.extend_from_slice(&(aad.len() as u64).to_le_bytes());
    mac_data.extend_from_slice(&(ct.len() as u64).to_le_bytes());
    poly1305_mac(otk, &mac_data)
}

fn ct_eq_16(a: &[u8; 16], b: &[u8; 16]) -> bool {
    let mut diff = 0u8;
    for i in 0..16 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

pub fn aead_seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> (Vec<u8>, [u8; 16]) {
    let block0 = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&block0[0..32]);
    let ct = chacha20_xor(key, 1, nonce, plaintext);
    let tag = poly1305_aead_tag(&otk, aad, &ct);
    (ct, tag)
}

pub fn aead_open(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    ct: &[u8],
    tag: &[u8; 16],
) -> Result<Vec<u8>, &'static str> {
    let block0 = chacha20_block(key, 0, nonce);
    let mut otk = [0u8; 32];
    otk.copy_from_slice(&block0[0..32]);
    let expected = poly1305_aead_tag(&otk, aad, ct);
    if !ct_eq_16(&expected, tag) {
        return Err("aead authentication failed");
    }
    Ok(chacha20_xor(key, 1, nonce, ct))
}

const ENC_MAGIC: [u8; 4] = *b"MENC";
const ENC_HEADER_LEN: usize = 4 + 4 + 12;

#[derive(Clone, Debug)]
pub struct WrappedDek {
    pub key_id: u32,
    pub nonce: [u8; 12],
    pub ciphertext: Vec<u8>,
    pub tag: [u8; 16],
}

pub struct RestKeyRing {
    kek: [u8; 32],
    active_key_id: u32,
    wrapped_deks: BTreeMap<u32, WrappedDek>,
}

impl RestKeyRing {
    pub fn new(kek: [u8; 32], initial_dek: [u8; 32]) -> Self {
        let mut ring = Self {
            kek,
            active_key_id: 0,
            wrapped_deks: BTreeMap::new(),
        };
        ring.rotate(initial_dek);
        ring
    }

    pub fn active_key_id(&self) -> u32 {
        self.active_key_id
    }

    pub fn key_count(&self) -> usize {
        self.wrapped_deks.len()
    }

    pub fn rotate(&mut self, new_dek: [u8; 32]) -> u32 {
        let next_id = self.active_key_id + 1;
        let mut nonce_seed = Vec::with_capacity(16);
        nonce_seed.extend_from_slice(b"michi-kek-wrap");
        nonce_seed.extend_from_slice(&next_id.to_le_bytes());
        let h = sha256(&nonce_seed);
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&h[0..12]);
        let (ct, tag) = aead_seal(&self.kek, &nonce, &next_id.to_le_bytes(), &new_dek);
        self.wrapped_deks.insert(
            next_id,
            WrappedDek {
                key_id: next_id,
                nonce,
                ciphertext: ct,
                tag,
            },
        );
        self.active_key_id = next_id;
        next_id
    }

    fn unwrap_dek(&self, key_id: u32) -> Result<[u8; 32], &'static str> {
        let w = self
            .wrapped_deks
            .get(&key_id)
            .ok_or("unknown encryption key id")?;
        let raw = aead_open(&self.kek, &w.nonce, &w.key_id.to_le_bytes(), &w.ciphertext, &w.tag)?;
        if raw.len() != 32 {
            return Err("invalid wrapped dek length");
        }
        let mut dek = [0u8; 32];
        dek.copy_from_slice(&raw);
        Ok(dek)
    }

    pub fn encrypt_block(&self, aad: &[u8], nonce: [u8; 12], plaintext: &[u8]) -> Result<Vec<u8>, &'static str> {
        let key_id = self.active_key_id;
        let dek = self.unwrap_dek(key_id)?;
        let mut full_aad = Vec::with_capacity(8 + aad.len());
        full_aad.extend_from_slice(&ENC_MAGIC);
        full_aad.extend_from_slice(&key_id.to_le_bytes());
        full_aad.extend_from_slice(aad);
        let (ct, tag) = aead_seal(&dek, &nonce, &full_aad, plaintext);

        let mut out = Vec::with_capacity(ENC_HEADER_LEN + ct.len() + 16);
        out.extend_from_slice(&ENC_MAGIC);
        out.extend_from_slice(&key_id.to_le_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out.extend_from_slice(&tag);
        Ok(out)
    }

    pub fn decrypt_block(&self, aad: &[u8], blob: &[u8]) -> Result<(u32, Vec<u8>), &'static str> {
        if blob.len() < ENC_HEADER_LEN + 16 {
            return Err("encrypted block truncated");
        }
        if blob[0..4] != ENC_MAGIC {
            return Err("invalid encrypted block magic");
        }
        let key_id = read_u32_le(blob, 4);
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&blob[8..20]);
        let ct = &blob[20..blob.len() - 16];
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&blob[blob.len() - 16..]);

        let dek = self.unwrap_dek(key_id)?;
        let mut full_aad = Vec::with_capacity(8 + aad.len());
        full_aad.extend_from_slice(&ENC_MAGIC);
        full_aad.extend_from_slice(&key_id.to_le_bytes());
        full_aad.extend_from_slice(aad);
        let pt = aead_open(&dek, &nonce, &full_aad, ct, &tag)?;
        Ok((key_id, pt))
    }

    pub fn reencrypt_block(&self, aad: &[u8], blob: &[u8], new_nonce: [u8; 12]) -> Result<Vec<u8>, &'static str> {
        let (_, pt) = self.decrypt_block(aad, blob)?;
        self.encrypt_block(aad, new_nonce, &pt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            hex_digest(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_digest(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex_digest(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn keyring_encrypt_rotate_rekey_and_tamper_reject() {
        let kek = sha256(b"michi-master-kek");
        let dek1 = sha256(b"dek-epoch-1");
        let dek2 = sha256(b"dek-epoch-2");
        let mut ring = RestKeyRing::new(kek, dek1);

        let aad = b"chunk-42";
        let pt = b"confidential transactional storage payload";
        let blob1 = ring.encrypt_block(aad, [1u8; 12], pt).unwrap();
        let (kid1, dec1) = ring.decrypt_block(aad, &blob1).unwrap();
        assert_eq!(kid1, 1);
        assert_eq!(dec1, pt);

        let new_id = ring.rotate(dek2);
        assert_eq!(new_id, 2);
        assert_eq!(ring.decrypt_block(aad, &blob1).unwrap().1, pt);

        let blob2 = ring.reencrypt_block(aad, &blob1, [2u8; 12]).unwrap();
        let (kid2, dec2) = ring.decrypt_block(aad, &blob2).unwrap();
        assert_eq!(kid2, 2);
        assert_eq!(dec2, pt);

        let mut tampered = blob2.clone();
        tampered[25] ^= 0x01;
        assert!(ring.decrypt_block(aad, &tampered).is_err());
        assert!(ring.decrypt_block(b"wrong-aad", &blob2).is_err());
    }
}
