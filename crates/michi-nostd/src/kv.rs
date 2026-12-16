use crate::alloc_mmap::MmapBytes;
use crate::sys::{
    sys_close, sys_fsync, sys_openat, sys_read, sys_write_all, O_CREAT, O_RDWR, O_TRUNC,
};

struct CorePcg32 {
    state: u64,
    inc: u64,
}

impl CorePcg32 {
    fn new(seed: u64, stream: u64) -> Self {
        let inc = (stream << 1) | 1;
        let mut r = Self { state: 0, inc };
        r.next_u32();
        r.state = r.state.wrapping_add(seed);
        r.next_u32();
        r
    }

    fn next_u32(&mut self) -> u32 {
        let old = self.state;
        self.state = old
            .wrapping_mul(6364136223846793005)
            .wrapping_add(self.inc);
        let xorshifted = (((old >> 18) ^ old) >> 27) as u32;
        let rot = (old >> 59) as u32;
        xorshifted.rotate_right(rot)
    }
}

const MAX_KV_SLOTS: usize = 64;

struct KvSlot {
    used: bool,
    key: MmapBytes,
    val: MmapBytes,
}

impl KvSlot {
    fn empty() -> Self {
        Self {
            used: false,
            key: MmapBytes::new(),
            val: MmapBytes::new(),
        }
    }
}

pub struct NoStdKv {
    slots: [KvSlot; MAX_KV_SLOTS],
    len: usize,
    wal_fd: Option<usize>,
}

impl NoStdKv {
    pub fn new() -> Self {
        Self {
            slots: [(); MAX_KV_SLOTS].map(|_| KvSlot::empty()),
            len: 0,
            wal_fd: None,
        }
    }

    pub fn open_durable(cstr_path: &[u8]) -> Result<Self, isize> {
        let fd = sys_openat(cstr_path, O_RDWR | O_CREAT | O_TRUNC, 0o644);
        if fd < 0 {
            return Err(fd);
        }
        let mut kv = Self::new();
        kv.wal_fd = Some(fd as usize);
        Ok(kv)
    }

    pub fn replay_from_wal(cstr_path: &[u8]) -> Result<Self, isize> {
        let fd = sys_openat(cstr_path, O_RDWR, 0o644);
        if fd < 0 {
            return Err(fd);
        }
        let mut raw = MmapBytes::with_capacity(256);
        let mut buf = [0u8; 512];
        loop {
            let n = sys_read(fd as usize, &mut buf);
            if n < 0 {
                let _ = sys_close(fd as usize);
                return Err(n);
            }
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n as usize]);
        }
        let _ = sys_close(fd as usize);

        let data = raw.as_slice();
        let mut kv = Self::new();
        let mut pos = 0usize;
        while pos + 8 <= data.len() {
            let klen = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                as usize;
            let vlen = u32::from_le_bytes([
                data[pos + 4],
                data[pos + 5],
                data[pos + 6],
                data[pos + 7],
            ]) as usize;
            pos += 8;
            if pos + klen + vlen > data.len() {
                break;
            }
            let key = &data[pos..pos + klen];
            let val = &data[pos + klen..pos + klen + vlen];
            kv.put_mem(key, val);
            pos += klen + vlen;
        }
        Ok(kv)
    }

    fn put_mem(&mut self, key: &[u8], val: &[u8]) {
        for slot in &mut self.slots {
            if slot.used && slot.key.as_slice() == key {
                slot.val.clear();
                slot.val.extend_from_slice(val);
                return;
            }
        }
        for slot in &mut self.slots {
            if !slot.used {
                slot.used = true;
                slot.key = MmapBytes::from_slice(key);
                slot.val = MmapBytes::from_slice(val);
                self.len += 1;
                return;
            }
        }
    }

    pub fn put(&mut self, key: &[u8], val: &[u8]) -> Result<(), isize> {
        if let Some(fd) = self.wal_fd {
            let mut rec = MmapBytes::with_capacity(8 + key.len() + val.len());
            rec.extend_from_slice(&(key.len() as u32).to_le_bytes());
            rec.extend_from_slice(&(val.len() as u32).to_le_bytes());
            rec.extend_from_slice(key);
            rec.extend_from_slice(val);
            sys_write_all(fd, rec.as_slice())?;
            let rc = sys_fsync(fd);
            if rc < 0 {
                return Err(rc);
            }
        }
        self.put_mem(key, val);
        Ok(())
    }

    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        for slot in &self.slots {
            if slot.used && slot.key.as_slice() == key {
                return Some(slot.val.as_slice());
            }
        }
        None
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn close(mut self) {
        if let Some(fd) = self.wal_fd.take() {
            let _ = sys_close(fd);
        }
    }
}

impl Drop for NoStdKv {
    fn drop(&mut self) {
        if let Some(fd) = self.wal_fd.take() {
            let _ = sys_close(fd);
        }
    }
}

fn push_u64_dec(out: &mut MmapBytes, mut v: u64) {
    if v == 0 {
        out.push(b'0');
        return;
    }
    let mut digits = [0u8; 20];
    let mut len = 0usize;
    while v > 0 {
        digits[len] = b'0' + ((v % 10) as u8);
        v /= 10;
        len += 1;
    }
    while len > 0 {
        len -= 1;
        out.push(digits[len]);
    }
}

pub fn run_workload_trace(
    seed: u64,
    ops: usize,
    wal_cstr: Option<&[u8]>,
) -> Result<(MmapBytes, bool), isize> {
    let mut rng = CorePcg32::new(seed, 26);
    let mut kv = match wal_cstr {
        Some(path) => NoStdKv::open_durable(path)?,
        None => NoStdKv::new(),
    };

    let keys: [&[u8]; 4] = [b"k0", b"k1", b"k2", b"k3"];
    let vals: [&[u8]; 4] = [b"v0", b"v1", b"v2", b"v3"];
    let mut trace = MmapBytes::with_capacity(ops * 36);

    for idx in 1..=(ops as u64) {
        let k = keys[(rng.next_u32() as usize) % keys.len()];
        if (rng.next_u32() & 1) == 0 {
            let v = vals[(rng.next_u32() as usize) % vals.len()];
            trace.extend_from_slice(b"I ");
            push_u64_dec(&mut trace, idx);
            trace.extend_from_slice(b" PUT ");
            trace.extend_from_slice(k);
            trace.push(b' ');
            trace.extend_from_slice(v);
            trace.push(b'\n');

            kv.put(k, v)?;

            trace.extend_from_slice(b"R ");
            push_u64_dec(&mut trace, idx);
            trace.extend_from_slice(b" PUT\n");
        } else {
            trace.extend_from_slice(b"I ");
            push_u64_dec(&mut trace, idx);
            trace.extend_from_slice(b" GET ");
            trace.extend_from_slice(k);
            trace.push(b'\n');

            let got = kv.get(k);

            trace.extend_from_slice(b"R ");
            push_u64_dec(&mut trace, idx);
            trace.extend_from_slice(b" GET ");
            match got {
                Some(val) => trace.extend_from_slice(val),
                None => trace.extend_from_slice(b"NONE"),
            }
            trace.push(b'\n');
        }
    }

    let mut replay_ok = true;
    if let Some(path) = wal_cstr {
        let mut expected: [Option<MmapBytes>; 4] = [None, None, None, None];
        for (i, &k) in keys.iter().enumerate() {
            if let Some(v) = kv.get(k) {
                expected[i] = Some(MmapBytes::from_slice(v));
            }
        }
        let expected_len = kv.len();
        kv.close();
        let replayed = NoStdKv::replay_from_wal(path)?;
        if replayed.len() != expected_len {
            replay_ok = false;
        } else {
            for (i, &k) in keys.iter().enumerate() {
                let want = expected[i].as_ref().map(|b| b.as_slice());
                if replayed.get(k) != want {
                    replay_ok = false;
                }
            }
        }
    }

    Ok((trace, replay_ok))
}
