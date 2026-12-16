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
    let full = data.len() / 64;
    for i in 0..full {
        sha256_compress(&mut state, &data[i * 64..(i + 1) * 64]);
    }
    let rem = &data[full * 64..];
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
    for (i, &w) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
    }
    out
}

fn sha256_compress(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            block[i * 4],
            block[i * 4 + 1],
            block[i * 4 + 2],
            block[i * 4 + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
        state[0], state[1], state[2], state[3], state[4], state[5], state[6], state[7],
    );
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

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hk = sha256(key);
        k_block[..32].copy_from_slice(&hk);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = Vec::with_capacity(64 + msg.len());
    let mut opad = Vec::with_capacity(64 + 32);
    for &b in &k_block {
        ipad.push(b ^ 0x36);
        opad.push(b ^ 0x5c);
    }
    ipad.extend_from_slice(msg);
    let inner = sha256(&ipad);
    opad.extend_from_slice(&inner);
    sha256(&opad)
}

pub fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_blk = Vec::with_capacity(salt.len() + 4);
    salt_blk.extend_from_slice(salt);
    salt_blk.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &salt_blk);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for i in 0..32 {
            out[i] ^= u[i];
        }
    }
    out
}

const B64_TABLE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    let mut i = 0usize;
    while i < input.len() {
        let b0 = input[i] as u32;
        let b1 = if i + 1 < input.len() {
            input[i + 1] as u32
        } else {
            0
        };
        let b2 = if i + 2 < input.len() {
            input[i + 2] as u32
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if i + 1 < input.len() {
            out.push(B64_TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(B64_TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

pub fn base64_decode(input: &str) -> Result<Vec<u8>, &'static str> {
    let bytes = input.as_bytes();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length");
    }
    let val = |c: u8| -> Result<u8, &'static str> {
        match c {
            b'A'..=b'Z' => Ok(c - b'A'),
            b'a'..=b'z' => Ok(c - b'a' + 26),
            b'0'..=b'9' => Ok(c - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("invalid base64 char"),
        }
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let mut i = 0usize;
    while i < bytes.len() {
        let a = val(bytes[i])? as u32;
        let b = val(bytes[i + 1])? as u32;
        let pad2 = bytes[i + 2] == b'=';
        let pad3 = bytes[i + 3] == b'=';
        let c = if pad2 { 0 } else { val(bytes[i + 2])? as u32 };
        let d = if pad3 { 0 } else { val(bytes[i + 3])? as u32 };
        let triple = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((triple >> 16) & 0xff) as u8);
        if !pad2 {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if !pad3 {
            out.push((triple & 0xff) as u8);
        }
        i += 4;
    }
    Ok(out)
}

pub fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Admin,
    Writer,
    Reader,
}

#[derive(Clone, Debug)]
pub struct ScramUser {
    pub username: String,
    pub role: Role,
    pub salt: Vec<u8>,
    pub iterations: u32,
    pub stored_key: [u8; 32],
    pub server_key: [u8; 32],
}

impl ScramUser {
    pub fn from_password(username: &str, password: &str, role: Role, salt: Vec<u8>, iterations: u32) -> Self {
        let salted = pbkdf2_hmac_sha256(password.as_bytes(), &salt, iterations);
        let client_key = hmac_sha256(&salted, b"Client Key");
        let stored_key = sha256(&client_key);
        let server_key = hmac_sha256(&salted, b"Server Key");
        Self {
            username: username.to_string(),
            role,
            salt,
            iterations,
            stored_key,
            server_key,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct UserStore {
    users: BTreeMap<String, ScramUser>,
}

impl UserStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_user(&mut self, username: &str, password: &str, role: Role, salt: &[u8], iterations: u32) {
        let u = ScramUser::from_password(username, password, role, salt.to_vec(), iterations);
        self.users.insert(username.to_string(), u);
    }

    pub fn get(&self, username: &str) -> Option<&ScramUser> {
        self.users.get(username)
    }
}

pub fn authorize_sql(role: Role, sql: &str) -> Result<(), &'static str> {
    let first = sql
        .trim_start()
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    match role {
        Role::Admin => Ok(()),
        Role::Writer => match first.as_str() {
            "CREATE" | "DROP" | "ALTER" | "GC" => Err("permission denied: role Writer cannot execute DDL/GC"),
            _ => Ok(()),
        },
        Role::Reader => match first.as_str() {
            "GET" | "SELECT" | "EXPLAIN" | "STATS" | "WITH" => Ok(()),
            _ => Err("permission denied: role Reader is read-only"),
        },
    }
}

pub struct ScramServerStep1 {
    pub username: String,
    pub combined_nonce: String,
    pub client_first_bare: String,
    pub server_first: String,
}

pub fn scram_server_handle_first(
    store: &UserStore,
    client_first: &str,
    server_nonce_suffix: &str,
) -> Result<ScramServerStep1, &'static str> {
    let bare = client_first
        .strip_prefix("n,,")
        .ok_or("unsupported gs2 header")?;
    let mut user = None;
    let mut cnonce = None;
    for part in bare.split(',') {
        if let Some(u) = part.strip_prefix("n=") {
            user = Some(u.to_string());
        } else if let Some(r) = part.strip_prefix("r=") {
            cnonce = Some(r.to_string());
        }
    }
    let username = user.ok_or("missing username in scram client-first")?;
    let cnonce = cnonce.ok_or("missing nonce in scram client-first")?;
    let rec = store.get(&username).ok_or("unknown user")?;
    let combined_nonce = format!("{}{}", cnonce, server_nonce_suffix);
    let server_first = format!(
        "r={},s={},i={}",
        combined_nonce,
        base64_encode(&rec.salt),
        rec.iterations
    );
    Ok(ScramServerStep1 {
        username,
        combined_nonce,
        client_first_bare: bare.to_string(),
        server_first,
    })
}

pub fn scram_server_verify_final(
    store: &UserStore,
    step1: &ScramServerStep1,
    client_final: &str,
) -> Result<(Role, String), &'static str> {
    let p_idx = client_final
        .find(",p=")
        .ok_or("missing proof in client-final")?;
    let without_proof = &client_final[..p_idx];
    let proof_b64 = &client_final[p_idx + 3..];
    let mut nonce_ok = false;
    for part in without_proof.split(',') {
        if let Some(r) = part.strip_prefix("r=") {
            nonce_ok = r == step1.combined_nonce;
        }
    }
    if !nonce_ok {
        return Err("scram nonce mismatch");
    }
    let proof_bytes = base64_decode(proof_b64)?;
    if proof_bytes.len() != 32 {
        return Err("invalid scram proof length");
    }
    let rec = store.get(&step1.username).ok_or("unknown user")?;
    let auth_msg = format!(
        "{},{},{}",
        step1.client_first_bare, step1.server_first, without_proof
    );
    let client_sig = hmac_sha256(&rec.stored_key, auth_msg.as_bytes());
    let mut recovered_client_key = [0u8; 32];
    for i in 0..32 {
        recovered_client_key[i] = proof_bytes[i] ^ client_sig[i];
    }
    let computed_stored = sha256(&recovered_client_key);
    if !ct_eq_32(&computed_stored, &rec.stored_key) {
        return Err("scram authentication failed");
    }
    let server_sig = hmac_sha256(&rec.server_key, auth_msg.as_bytes());
    Ok((rec.role, format!("v={}", base64_encode(&server_sig))))
}

pub fn scram_client_first(username: &str, client_nonce: &str) -> String {
    format!("n,,n={},r={}", username, client_nonce)
}

pub fn scram_client_final(
    password: &str,
    client_first: &str,
    server_first: &str,
) -> Result<(String, [u8; 32]), &'static str> {
    let bare = client_first
        .strip_prefix("n,,")
        .ok_or("invalid client-first")?;
    let mut nonce = None;
    let mut salt_b64 = None;
    let mut iters = None;
    for part in server_first.split(',') {
        if let Some(r) = part.strip_prefix("r=") {
            nonce = Some(r);
        } else if let Some(s) = part.strip_prefix("s=") {
            salt_b64 = Some(s);
        } else if let Some(i) = part.strip_prefix("i=") {
            iters = i.parse::<u32>().ok();
        }
    }
    let r = nonce.ok_or("missing nonce")?;
    let salt = base64_decode(salt_b64.ok_or("missing salt")?)?;
    let i = iters.ok_or("missing iterations")?;

    let without_proof = format!("c=biws,r={}", r);
    let auth_msg = format!("{},{},{}", bare, server_first, without_proof);
    let salted = pbkdf2_hmac_sha256(password.as_bytes(), &salt, i);
    let client_key = hmac_sha256(&salted, b"Client Key");
    let stored_key = sha256(&client_key);
    let client_sig = hmac_sha256(&stored_key, auth_msg.as_bytes());
    let mut proof = [0u8; 32];
    for idx in 0..32 {
        proof[idx] = client_key[idx] ^ client_sig[idx];
    }
    let server_key = hmac_sha256(&salted, b"Server Key");
    let expected_server_sig = hmac_sha256(&server_key, auth_msg.as_bytes());
    Ok((
        format!("{},p={}", without_proof, base64_encode(&proof)),
        expected_server_sig,
    ))
}

pub fn scram_client_verify_server_final(
    server_final: &str,
    expected_server_sig: &[u8; 32],
) -> bool {
    match server_final.strip_prefix("v=") {
        Some(v) => match base64_decode(v) {
            Ok(bytes) if bytes.len() == 32 => {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                ct_eq_32(&arr, expected_server_sig)
            }
            _ => false,
        },
        None => false,
    }
}

pub struct AuthSelftestReport {
    pub seed: u64,
    pub rfc_vectors: bool,
    pub scram_mutual_ok: bool,
    pub bad_pw_rejected: bool,
    pub rbac_enforced: bool,
}

impl AuthSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.rfc_vectors && self.scram_mutual_ok && self.bad_pw_rejected && self.rbac_enforced
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} rfc_vectors={} scram_mutual_ok={} bad_pw_rejected={} rbac_enforced={}\n",
            self.seed,
            self.rfc_vectors,
            self.scram_mutual_ok,
            self.bad_pw_rejected,
            self.rbac_enforced
        )
    }
}

fn hex32(b: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for &x in b {
        s.push_str(&format!("{:02x}", x));
    }
    s
}

pub fn selftest_auth(seed: u64) -> AuthSelftestReport {
    let hmac_tc2 = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
    let pbkdf_v = pbkdf2_hmac_sha256(b"password", b"salt", 2);
    let rfc_vectors = hex32(&hmac_tc2)
        == "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        && hex32(&pbkdf_v)
            == "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43";

    let mut store = UserStore::new();
    store.add_user("admin", "adm-pass", Role::Admin, b"salt-admin-01", 4096);
    store.add_user("writer", "wrt-pass", Role::Writer, b"salt-writer-02", 4096);
    store.add_user("reader", "rdr-pass", Role::Reader, b"salt-reader-03", 4096);

    let c1 = scram_client_first("admin", "cNonce42");
    let step1 = scram_server_handle_first(&store, &c1, "sNonce99").unwrap();
    let (c_fin, exp_srv) = scram_client_final("adm-pass", &c1, &step1.server_first).unwrap();
    let (role, s_fin) = scram_server_verify_final(&store, &step1, &c_fin).unwrap();
    let scram_mutual_ok =
        role == Role::Admin && scram_client_verify_server_final(&s_fin, &exp_srv);

    let (bad_fin, _) = scram_client_final("wrong-pass", &c1, &step1.server_first).unwrap();
    let bad_pw_rejected = scram_server_verify_final(&store, &step1, &bad_fin).is_err();

    let rbac_enforced = authorize_sql(Role::Admin, "CREATE TABLE t (id INT);").is_ok()
        && authorize_sql(Role::Admin, "DROP TABLE t;").is_ok()
        && authorize_sql(Role::Writer, "INSERT INTO t VALUES (1);").is_ok()
        && authorize_sql(Role::Writer, "PUT 'k' 'v';").is_ok()
        && authorize_sql(Role::Writer, "DROP TABLE t;").is_err()
        && authorize_sql(Role::Writer, "CREATE TABLE x (id INT);").is_err()
        && authorize_sql(Role::Reader, "SELECT * FROM t;").is_ok()
        && authorize_sql(Role::Reader, "GET 'k';").is_ok()
        && authorize_sql(Role::Reader, "PUT 'k' 'v';").is_err()
        && authorize_sql(Role::Reader, "INSERT INTO t VALUES (1);").is_err();

    AuthSelftestReport {
        seed,
        rfc_vectors,
        scram_mutual_ok,
        bad_pw_rejected,
        rbac_enforced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scram_sha256_rfc_vectors_mutual_auth_and_rbac() {
        let rep = selftest_auth(42);
        assert!(rep.is_ok(), "{}", rep.render());
    }
}
