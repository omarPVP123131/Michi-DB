use std::collections::HashMap;

use michi_wal::{decode_u64, encode_u64};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EliasFano {
    len: usize,
    low_width: u32,
    max_val: u64,
    low_bits: Vec<u64>,
    high_bits: Vec<u64>,
}

impl EliasFano {
    pub fn encode(values: &[u64]) -> Result<Self, &'static str> {
        if values.is_empty() {
            return Ok(Self {
                len: 0,
                low_width: 0,
                max_val: 0,
                low_bits: Vec::new(),
                high_bits: Vec::new(),
            });
        }
        for w in values.windows(2) {
            if w[1] < w[0] {
                return Err("elias-fano requires monotonically non-decreasing sequence");
            }
        }
        let n = values.len();
        let max_val = values[n - 1];
        let ratio = max_val / (n as u64);
        let low_width = if ratio == 0 {
            0
        } else {
            (63 - ratio.leading_zeros()).min(63)
        };

        let low_total_bits = n.saturating_mul(low_width as usize);
        let mut low_bits = vec![0u64; (low_total_bits + 63) / 64];
        let low_mask = if low_width == 0 {
            0
        } else {
            (1u64 << low_width) - 1
        };

        let max_high = (max_val >> low_width) as usize;
        let high_total_bits = max_high + n;
        let mut high_bits = vec![0u64; (high_total_bits + 63) / 64];

        for (i, &v) in values.iter().enumerate() {
            if low_width > 0 {
                let low = v & low_mask;
                let bit_pos = i * (low_width as usize);
                let word_idx = bit_pos / 64;
                let bit_off = bit_pos % 64;
                low_bits[word_idx] |= low << bit_off;
                if bit_off + (low_width as usize) > 64 {
                    low_bits[word_idx + 1] |= low >> (64 - bit_off);
                }
            }
            let high = (v >> low_width) as usize;
            let pos = high + i;
            high_bits[pos / 64] |= 1u64 << (pos % 64);
        }

        Ok(Self {
            len: n,
            low_width,
            max_val,
            low_bits,
            high_bits,
        })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn compressed_bytes(&self) -> usize {
        24 + (self.low_bits.len() + self.high_bits.len()) * 8
    }

    fn read_low(&self, idx: usize) -> u64 {
        if self.low_width == 0 {
            return 0;
        }
        let low_mask = (1u64 << self.low_width) - 1;
        let bit_pos = idx * (self.low_width as usize);
        let word_idx = bit_pos / 64;
        let bit_off = bit_pos % 64;
        let mut v = self.low_bits[word_idx] >> bit_off;
        if bit_off + (self.low_width as usize) > 64 {
            v |= self.low_bits[word_idx + 1] << (64 - bit_off);
        }
        v & low_mask
    }

    fn select1(&self, mut rank: usize) -> usize {
        for (wi, &word) in self.high_bits.iter().enumerate() {
            let ones = word.count_ones() as usize;
            if rank < ones {
                let mut w = word;
                for _ in 0..rank {
                    w &= w - 1;
                }
                return wi * 64 + (w.trailing_zeros() as usize);
            }
            rank -= ones;
        }
        unreachable!("rank out of bounds")
    }

    fn select0(&self, mut kth_one_based: usize) -> usize {
        for (wi, &word) in self.high_bits.iter().enumerate() {
            let inv = !word;
            let zeros = inv.count_ones() as usize;
            if kth_one_based <= zeros {
                let mut w = inv;
                for _ in 1..kth_one_based {
                    w &= w - 1;
                }
                return wi * 64 + (w.trailing_zeros() as usize);
            }
            kth_one_based -= zeros;
        }
        self.high_bits.len() * 64
    }

    pub fn get(&self, idx: usize) -> Option<u64> {
        if idx >= self.len {
            return None;
        }
        let pos = self.select1(idx);
        let high = (pos - idx) as u64;
        let low = self.read_low(idx);
        Some((high << self.low_width) | low)
    }

    pub fn decode_all(&self) -> Vec<u64> {
        let mut out = Vec::with_capacity(self.len);
        let mut idx = 0usize;
        for (wi, &word) in self.high_bits.iter().enumerate() {
            let mut w = word;
            while w != 0 {
                let tz = w.trailing_zeros() as usize;
                let pos = wi * 64 + tz;
                let high = (pos - idx) as u64;
                let low = self.read_low(idx);
                out.push((high << self.low_width) | low);
                idx += 1;
                w &= w - 1;
            }
        }
        out
    }

    pub fn next_geq(&self, target: u64) -> Option<(usize, u64)> {
        if self.len == 0 || target > self.max_val {
            return None;
        }
        let target_high = (target >> self.low_width) as usize;
        let mut idx = if target_high == 0 {
            0
        } else {
            let zpos = self.select0(target_high);
            zpos + 1 - target_high
        };
        while idx < self.len {
            if let Some(v) = self.get(idx) {
                if v >= target {
                    return Some((idx, v));
                }
            }
            idx += 1;
        }
        None
    }
}

pub struct LzBlock;

const HASH_BITS: usize = 12;
const HASH_SIZE: usize = 1 << HASH_BITS;
const MIN_MATCH: usize = 4;
const MAX_OFFSET: usize = 65_535;

fn hash4(data: &[u8], pos: usize) -> usize {
    let mut b = [0u8; 4];
    b.copy_from_slice(&data[pos..pos + 4]);
    let v = u32::from_le_bytes(b);
    (v.wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize
}

fn write_ext_len(out: &mut Vec<u8>, mut extra: usize) {
    while extra >= 255 {
        out.push(255);
        extra -= 255;
    }
    out.push(extra as u8);
}

impl LzBlock {
    pub fn compress(input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + input.len());
        out.extend_from_slice(&(input.len() as u32).to_le_bytes());
        if input.is_empty() {
            return out;
        }

        let mut table = [u32::MAX; HASH_SIZE];
        let mut anchor = 0usize;
        let mut pos = 0usize;
        let limit = input.len().saturating_sub(MIN_MATCH);

        while pos <= limit && input.len() >= MIN_MATCH {
            let h = hash4(input, pos);
            let cand = table[h];
            table[h] = pos as u32;

            let mut matched = false;
            if cand != u32::MAX {
                let c = cand as usize;
                let dist = pos - c;
                if dist > 0
                    && dist <= MAX_OFFSET
                    && input[c..c + 4] == input[pos..pos + 4]
                {
                    let mut mlen = MIN_MATCH;
                    while pos + mlen < input.len() && input[c + mlen] == input[pos + mlen] {
                        mlen += 1;
                    }
                    let lit_len = pos - anchor;
                    let lit_nib = lit_len.min(15) as u8;
                    let match_nib = (mlen - MIN_MATCH).min(15) as u8;
                    out.push((lit_nib << 4) | match_nib);
                    if lit_len >= 15 {
                        write_ext_len(&mut out, lit_len - 15);
                    }
                    out.extend_from_slice(&input[anchor..pos]);
                    out.extend_from_slice(&(dist as u16).to_le_bytes());
                    if mlen - MIN_MATCH >= 15 {
                        write_ext_len(&mut out, mlen - MIN_MATCH - 15);
                    }
                    pos += mlen;
                    anchor = pos;
                    matched = true;
                }
            }
            if !matched {
                pos += 1;
            }
        }

        if anchor < input.len() {
            let lit_len = input.len() - anchor;
            let lit_nib = lit_len.min(15) as u8;
            out.push(lit_nib << 4);
            if lit_len >= 15 {
                write_ext_len(&mut out, lit_len - 15);
            }
            out.extend_from_slice(&input[anchor..]);
        }

        out
    }

    pub fn decompress(input: &[u8]) -> Result<Vec<u8>, &'static str> {
        if input.len() < 4 {
            return Err("lz block truncated header");
        }
        let mut hdr = [0u8; 4];
        hdr.copy_from_slice(&input[0..4]);
        let orig_len = u32::from_le_bytes(hdr) as usize;
        let mut out = Vec::with_capacity(orig_len);
        let mut cur = 4usize;

        while cur < input.len() {
            let token = input[cur];
            cur += 1;

            let mut lit_len = (token >> 4) as usize;
            if lit_len == 15 {
                loop {
                    if cur >= input.len() {
                        return Err("lz truncated literal length");
                    }
                    let b = input[cur] as usize;
                    cur += 1;
                    lit_len += b;
                    if b < 255 {
                        break;
                    }
                }
            }
            if cur + lit_len > input.len() {
                return Err("lz truncated literals");
            }
            out.extend_from_slice(&input[cur..cur + lit_len]);
            cur += lit_len;

            if cur == input.len() {
                break;
            }

            if cur + 2 > input.len() {
                return Err("lz truncated offset");
            }
            let offset = u16::from_le_bytes([input[cur], input[cur + 1]]) as usize;
            cur += 2;
            if offset == 0 || offset > out.len() {
                return Err("lz invalid match offset");
            }

            let mut match_len = ((token & 0x0f) as usize) + MIN_MATCH;
            if (token & 0x0f) == 15 {
                loop {
                    if cur >= input.len() {
                        return Err("lz truncated match length");
                    }
                    let b = input[cur] as usize;
                    cur += 1;
                    match_len += b;
                    if b < 255 {
                        break;
                    }
                }
            }
            if out.len() + match_len > orig_len {
                return Err("lz match overflows output");
            }
            for _ in 0..match_len {
                let b = out[out.len() - offset];
                out.push(b);
            }
        }

        if out.len() != orig_len {
            return Err("lz decompressed length mismatch");
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictColumn {
    dict: Vec<Vec<u8>>,
    runs_encoded: Vec<u8>,
    len: usize,
    raw_bytes: usize,
}

impl DictColumn {
    pub fn encode(values: &[&[u8]]) -> Self {
        let mut dict: Vec<Vec<u8>> = Vec::new();
        let mut index: HashMap<&[u8], u32> = HashMap::new();
        let mut runs_encoded = Vec::new();
        let mut raw_bytes = 0usize;

        let mut cur_id: Option<u32> = None;
        let mut cur_run: u64 = 0;

        for &val in values {
            raw_bytes += val.len();
            let id = match index.get(val) {
                Some(&existing) => existing,
                None => {
                    let next = dict.len() as u32;
                    dict.push(val.to_vec());
                    index.insert(val, next);
                    next
                }
            };
            match cur_id {
                Some(prev) if prev == id => {
                    cur_run += 1;
                }
                Some(prev) => {
                    runs_encoded.extend_from_slice(&encode_u64(prev as u64));
                    runs_encoded.extend_from_slice(&encode_u64(cur_run));
                    cur_id = Some(id);
                    cur_run = 1;
                }
                None => {
                    cur_id = Some(id);
                    cur_run = 1;
                }
            }
        }
        if let Some(prev) = cur_id {
            runs_encoded.extend_from_slice(&encode_u64(prev as u64));
            runs_encoded.extend_from_slice(&encode_u64(cur_run));
        }

        Self {
            dict,
            runs_encoded,
            len: values.len(),
            raw_bytes,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn cardinality(&self) -> usize {
        self.dict.len()
    }

    pub fn raw_bytes(&self) -> usize {
        self.raw_bytes
    }

    pub fn compressed_bytes(&self) -> usize {
        let dict_bytes: usize = self.dict.iter().map(|s| s.len() + 4).sum();
        dict_bytes + self.runs_encoded.len()
    }

    pub fn lookup_id(&self, needle: &[u8]) -> Option<u32> {
        self.dict
            .iter()
            .position(|entry| entry.as_slice() == needle)
            .map(|p| p as u32)
    }

    pub fn iter_runs(&self) -> Vec<(u32, usize)> {
        let mut runs = Vec::new();
        let mut pos = 0usize;
        while pos < self.runs_encoded.len() {
            let (id, n1) = decode_u64(&self.runs_encoded[pos..]).expect("valid dict varint id");
            pos += n1;
            let (run, n2) = decode_u64(&self.runs_encoded[pos..]).expect("valid dict varint run");
            pos += n2;
            runs.push((id as u32, run as usize));
        }
        runs
    }

    pub fn get(&self, idx: usize) -> Option<&[u8]> {
        if idx >= self.len {
            return None;
        }
        let mut seen = 0usize;
        let mut pos = 0usize;
        while pos < self.runs_encoded.len() {
            let (id, n1) = decode_u64(&self.runs_encoded[pos..]).ok()?;
            pos += n1;
            let (run, n2) = decode_u64(&self.runs_encoded[pos..]).ok()?;
            pos += n2;
            let run = run as usize;
            if idx < seen + run {
                return self.dict.get(id as usize).map(Vec::as_slice);
            }
            seen += run;
        }
        None
    }

    pub fn decode_all(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::with_capacity(self.len);
        for (id, run) in self.iter_runs() {
            let val = &self.dict[id as usize];
            for _ in 0..run {
                out.push(val.clone());
            }
        }
        out
    }

    pub fn count_eq(&self, needle: &[u8]) -> usize {
        let target = match self.lookup_id(needle) {
            Some(id) => id,
            None => return 0,
        };
        let mut total = 0usize;
        let mut pos = 0usize;
        while pos < self.runs_encoded.len() {
            let (id, n1) = decode_u64(&self.runs_encoded[pos..]).expect("valid id");
            pos += n1;
            let (run, n2) = decode_u64(&self.runs_encoded[pos..]).expect("valid run");
            pos += n2;
            if id as u32 == target {
                total += run as usize;
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use michi_rng::Pcg32;

    #[test]
    fn elias_fano_roundtrip_and_next_geq() {
        let mut rng = Pcg32::new(1337, 1);
        let mut vals = Vec::with_capacity(1000);
        let mut cur = 10_000u64;
        for _ in 0..1000 {
            cur += (rng.next_u32() % 50) as u64;
            vals.push(cur);
        }
        let ef = EliasFano::encode(&vals).unwrap();
        assert_eq!(ef.len(), vals.len());
        assert_eq!(ef.decode_all(), vals);
        for (i, &v) in vals.iter().enumerate() {
            assert_eq!(ef.get(i), Some(v));
        }
        assert!(ef.compressed_bytes() < vals.len() * 8 / 2);

        for probe in [0u64, vals[0], vals[0] + 1, vals[500] - 1, vals[500], vals[999], vals[999] + 1] {
            let expected = vals
                .iter()
                .enumerate()
                .find(|&(_, &v)| v >= probe)
                .map(|(i, &v)| (i, v));
            assert_eq!(ef.next_geq(probe), expected);
        }
        assert!(EliasFano::encode(&[5, 3]).is_err());
        assert_eq!(EliasFano::encode(&[]).unwrap().decode_all(), Vec::<u64>::new());
    }

    #[test]
    fn lz_block_roundtrip_repetitive_and_random() {
        assert_eq!(LzBlock::decompress(&LzBlock::compress(b"")).unwrap(), b"");
        assert_eq!(LzBlock::decompress(&LzBlock::compress(b"abc")).unwrap(), b"abc");

        let mut repetitive = Vec::new();
        for i in 0..200 {
            repetitive.extend_from_slice(b"region=us-east-1;service=payments;status=ok;");
            if i % 10 == 0 {
                repetitive.extend_from_slice(b"aaaaaaaaaaaaaaaaaaaaaaaaaaaa");
            }
        }
        let comp = LzBlock::compress(&repetitive);
        assert!(comp.len() < repetitive.len() / 4);
        assert_eq!(LzBlock::decompress(&comp).unwrap(), repetitive);

        let mut rng = Pcg32::new(99, 2);
        let random: Vec<u8> = (0..2048).map(|_| (rng.next_u32() & 0xff) as u8).collect();
        let comp_rand = LzBlock::compress(&random);
        assert_eq!(LzBlock::decompress(&comp_rand).unwrap(), random);
    }

    #[test]
    fn dict_column_roundtrip_and_count() {
        let mut rows: Vec<&[u8]> = Vec::new();
        for _ in 0..120 {
            rows.push(b"us-east-1");
        }
        for _ in 0..80 {
            rows.push(b"eu-west-1");
        }
        for _ in 0..50 {
            rows.push(b"ap-south-1");
        }
        let col = DictColumn::encode(&rows);
        assert_eq!(col.len(), 250);
        assert_eq!(col.cardinality(), 3);
        assert!(col.compressed_bytes() < col.raw_bytes() / 10);
        assert_eq!(col.count_eq(b"eu-west-1"), 80);
        assert_eq!(col.count_eq(b"missing"), 0);
        assert_eq!(col.get(0), Some(&b"us-east-1"[..]));
        assert_eq!(col.get(150), Some(&b"eu-west-1"[..]));
        assert_eq!(col.get(249), Some(&b"ap-south-1"[..]));
        assert_eq!(col.get(250), None);
        let decoded = col.decode_all();
        assert_eq!(decoded.len(), rows.len());
        for (a, b) in decoded.iter().zip(rows.iter()) {
            assert_eq!(a.as_slice(), *b);
        }
    }
}
