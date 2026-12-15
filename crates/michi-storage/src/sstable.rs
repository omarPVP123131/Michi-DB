use michi_wal::{crc32c, decode_u64, encode_u64, RawFile, SysError};

use crate::bloom::BloomFilter;
use crate::skiplist::Entry;

pub const SST_MAGIC: [u8; 4] = *b"MSST";
pub const SST_VERSION: u8 = 1;
pub const FOOTER_LEN: usize = 52;
const ENTRY_VALUE: u8 = 1;
const ENTRY_TOMBSTONE: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SstError {
    Sys(SysError),
    EmptyTable,
    TooShort,
    BadMagic,
    UnsupportedVersion(u8),
    CorruptedFooter,
    CorruptedIndex,
    CorruptedBloom,
    CorruptedBlock { offset: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SstLookup {
    Found(Vec<u8>),
    Deleted,
    Missing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LookupStats {
    pub bloom_skipped: bool,
    pub blocks_read: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexEntry {
    pub first_key: Vec<u8>,
    pub last_key: Vec<u8>,
    pub offset: u64,
    pub size: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SstMeta {
    pub level: u8,
    pub entry_count: u64,
    pub block_count: usize,
    pub file_size: u64,
    pub max_lsn: u64,
    pub min_key: Vec<u8>,
    pub max_key: Vec<u8>,
}

fn read_u32_le(data: &[u8], at: usize) -> u32 {
    let mut b = [0u8; 4];
    b.copy_from_slice(&data[at..at + 4]);
    u32::from_le_bytes(b)
}

fn read_u64_le(data: &[u8], at: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&data[at..at + 8]);
    u64::from_le_bytes(b)
}

fn encode_block_entry(out: &mut Vec<u8>, key: &[u8], lsn: u64, entry: &Entry) {
    out.extend_from_slice(&encode_u64(lsn));
    match entry {
        Entry::Value(value) => {
            out.push(ENTRY_VALUE);
            out.extend_from_slice(&encode_u64(key.len() as u64));
            out.extend_from_slice(&encode_u64(value.len() as u64));
            out.extend_from_slice(key);
            out.extend_from_slice(value);
        }
        Entry::Tombstone => {
            out.push(ENTRY_TOMBSTONE);
            out.extend_from_slice(&encode_u64(key.len() as u64));
            out.extend_from_slice(key);
        }
    }
}

fn decode_block(slice: &[u8], offset: u64) -> Result<Vec<(Vec<u8>, u64, Entry)>, SstError> {
    if slice.len() < 4 {
        return Err(SstError::CorruptedBlock { offset });
    }
    let body_len = slice.len() - 4;
    let body = &slice[..body_len];
    let expected = read_u32_le(slice, body_len);
    if crc32c(body) != expected {
        return Err(SstError::CorruptedBlock { offset });
    }
    let mut entries = Vec::new();
    let mut pos = 0usize;
    while pos < body.len() {
        let (lsn, u0) =
            decode_u64(&body[pos..]).map_err(|_| SstError::CorruptedBlock { offset })?;
        pos += u0;
        if pos >= body.len() {
            return Err(SstError::CorruptedBlock { offset });
        }
        let kind = body[pos];
        pos += 1;
        let (klen, u1) =
            decode_u64(&body[pos..]).map_err(|_| SstError::CorruptedBlock { offset })?;
        pos += u1;
        let klen = klen as usize;
        match kind {
            ENTRY_VALUE => {
                let (vlen, u2) =
                    decode_u64(&body[pos..]).map_err(|_| SstError::CorruptedBlock { offset })?;
                pos += u2;
                let vlen = vlen as usize;
                if pos + klen + vlen > body.len() {
                    return Err(SstError::CorruptedBlock { offset });
                }
                let key = body[pos..pos + klen].to_vec();
                pos += klen;
                let value = body[pos..pos + vlen].to_vec();
                pos += vlen;
                entries.push((key, lsn, Entry::Value(value)));
            }
            ENTRY_TOMBSTONE => {
                if pos + klen > body.len() {
                    return Err(SstError::CorruptedBlock { offset });
                }
                let key = body[pos..pos + klen].to_vec();
                pos += klen;
                entries.push((key, lsn, Entry::Tombstone));
            }
            _ => return Err(SstError::CorruptedBlock { offset }),
        }
    }
    Ok(entries)
}

fn encode_index(index: &[IndexEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(index.len() as u32).to_le_bytes());
    for entry in index {
        out.extend_from_slice(&encode_u64(entry.first_key.len() as u64));
        out.extend_from_slice(&entry.first_key);
        out.extend_from_slice(&encode_u64(entry.last_key.len() as u64));
        out.extend_from_slice(&entry.last_key);
        out.extend_from_slice(&entry.offset.to_le_bytes());
        out.extend_from_slice(&entry.size.to_le_bytes());
    }
    let crc = crc32c(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

fn decode_index(data: &[u8]) -> Result<Vec<IndexEntry>, SstError> {
    if data.len() < 8 {
        return Err(SstError::CorruptedIndex);
    }
    let body_len = data.len() - 4;
    let body = &data[..body_len];
    if crc32c(body) != read_u32_le(data, body_len) {
        return Err(SstError::CorruptedIndex);
    }
    let count = read_u32_le(body, 0) as usize;
    let mut pos = 4usize;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let (flen, u1) = decode_u64(&body[pos..]).map_err(|_| SstError::CorruptedIndex)?;
        pos += u1;
        let flen = flen as usize;
        if pos + flen > body.len() {
            return Err(SstError::CorruptedIndex);
        }
        let first_key = body[pos..pos + flen].to_vec();
        pos += flen;

        let (llen, u2) = decode_u64(&body[pos..]).map_err(|_| SstError::CorruptedIndex)?;
        pos += u2;
        let llen = llen as usize;
        if pos + llen + 12 > body.len() {
            return Err(SstError::CorruptedIndex);
        }
        let last_key = body[pos..pos + llen].to_vec();
        pos += llen;

        let offset = read_u64_le(body, pos);
        pos += 8;
        let size = read_u32_le(body, pos);
        pos += 4;
        entries.push(IndexEntry {
            first_key,
            last_key,
            offset,
            size,
        });
    }
    if pos != body.len() || entries.is_empty() {
        return Err(SstError::CorruptedIndex);
    }
    Ok(entries)
}

pub struct SstBuilder;

impl SstBuilder {
    pub fn write_from_entries(
        path: &[u8],
        level: u8,
        block_size: usize,
        entries: &[(Vec<u8>, u64, Entry)],
    ) -> Result<SstMeta, SstError> {
        if entries.is_empty() {
            return Err(SstError::EmptyTable);
        }
        let target_block = block_size.max(64);
        let mut buf = Vec::new();
        let mut index = Vec::new();
        let mut bloom = BloomFilter::new(entries.len(), 10);
        let mut max_lsn = 0u64;

        let mut block_buf = Vec::new();
        let mut block_first: Option<Vec<u8>> = None;
        let mut block_last: Option<Vec<u8>> = None;

        for (key, lsn, entry) in entries {
            if *lsn > max_lsn {
                max_lsn = *lsn;
            }
            bloom.insert(key);

            let key_changed = match &block_last {
                Some(prev) => prev.as_slice() != key.as_slice(),
                None => false,
            };
            if !block_buf.is_empty() && block_buf.len() >= target_block && key_changed {
                let offset = buf.len() as u64;
                let crc = crc32c(&block_buf);
                block_buf.extend_from_slice(&crc.to_le_bytes());
                let size = block_buf.len() as u32;
                buf.extend_from_slice(&block_buf);
                index.push(IndexEntry {
                    first_key: block_first.take().unwrap(),
                    last_key: block_last.take().unwrap(),
                    offset,
                    size,
                });
                block_buf.clear();
            }

            if block_first.is_none() {
                block_first = Some(key.clone());
            }
            block_last = Some(key.clone());
            encode_block_entry(&mut block_buf, key, *lsn, entry);
        }

        if !block_buf.is_empty() {
            let offset = buf.len() as u64;
            let crc = crc32c(&block_buf);
            block_buf.extend_from_slice(&crc.to_le_bytes());
            let size = block_buf.len() as u32;
            buf.extend_from_slice(&block_buf);
            index.push(IndexEntry {
                first_key: block_first.take().unwrap(),
                last_key: block_last.take().unwrap(),
                offset,
                size,
            });
        }

        let index_offset = buf.len() as u64;
        let encoded_index = encode_index(&index);
        let index_len = encoded_index.len() as u32;
        buf.extend_from_slice(&encoded_index);

        let bloom_offset = buf.len() as u64;
        let mut encoded_bloom = bloom.encode();
        let bloom_crc = crc32c(&encoded_bloom);
        encoded_bloom.extend_from_slice(&bloom_crc.to_le_bytes());
        let bloom_len = encoded_bloom.len() as u32;
        buf.extend_from_slice(&encoded_bloom);

        let mut footer = Vec::with_capacity(FOOTER_LEN);
        footer.extend_from_slice(&SST_MAGIC);
        footer.push(SST_VERSION);
        footer.push(level);
        footer.extend_from_slice(&0u16.to_le_bytes());
        footer.extend_from_slice(&index_offset.to_le_bytes());
        footer.extend_from_slice(&index_len.to_le_bytes());
        footer.extend_from_slice(&bloom_offset.to_le_bytes());
        footer.extend_from_slice(&bloom_len.to_le_bytes());
        footer.extend_from_slice(&(entries.len() as u64).to_le_bytes());
        footer.extend_from_slice(&max_lsn.to_le_bytes());
        let footer_crc = crc32c(&footer);
        footer.extend_from_slice(&footer_crc.to_le_bytes());
        buf.extend_from_slice(&footer);

        let file = RawFile::create(path).map_err(SstError::Sys)?;
        file.write_all(&buf).map_err(SstError::Sys)?;
        file.fsync().map_err(SstError::Sys)?;

        let min_key = index.first().unwrap().first_key.clone();
        let max_key = index.last().unwrap().last_key.clone();
        Ok(SstMeta {
            level,
            entry_count: entries.len() as u64,
            block_count: index.len(),
            file_size: buf.len() as u64,
            max_lsn,
            min_key,
            max_key,
        })
    }
}

pub struct SstReader {
    mmap: michi_wal::sys::Mmap,
    _file: RawFile,
    index: Vec<IndexEntry>,
    bloom: BloomFilter,
    meta: SstMeta,
}

impl SstReader {
    pub fn open(path: &[u8]) -> Result<Self, SstError> {
        let file = RawFile::open(path).map_err(SstError::Sys)?;
        let file_size = file.len().map_err(SstError::Sys)?;
        if (file_size as usize) < FOOTER_LEN {
            return Err(SstError::TooShort);
        }
        let mmap = file.mmap_ro(file_size as usize).map_err(SstError::Sys)?;
        let data = mmap.as_slice();
        let footer_start = data.len() - FOOTER_LEN;
        let footer = &data[footer_start..];

        if footer[0..4] != SST_MAGIC {
            return Err(SstError::BadMagic);
        }
        let version = footer[4];
        if version != SST_VERSION {
            return Err(SstError::UnsupportedVersion(version));
        }
        if crc32c(&footer[..48]) != read_u32_le(footer, 48) {
            return Err(SstError::CorruptedFooter);
        }

        let level = footer[5];
        let index_offset = read_u64_le(footer, 8) as usize;
        let index_len = read_u32_le(footer, 16) as usize;
        let bloom_offset = read_u64_le(footer, 20) as usize;
        let bloom_len = read_u32_le(footer, 28) as usize;
        let entry_count = read_u64_le(footer, 32);
        let max_lsn = read_u64_le(footer, 40);

        if index_offset
            .checked_add(index_len)
            .map(|end| end > footer_start)
            .unwrap_or(true)
        {
            return Err(SstError::CorruptedIndex);
        }
        if bloom_offset
            .checked_add(bloom_len)
            .map(|end| end > footer_start || bloom_len < 9)
            .unwrap_or(true)
        {
            return Err(SstError::CorruptedBloom);
        }

        let index = decode_index(&data[index_offset..index_offset + index_len])?;
        let bloom_slice = &data[bloom_offset..bloom_offset + bloom_len];
        let bloom_body = &bloom_slice[..bloom_len - 4];
        if crc32c(bloom_body) != read_u32_le(bloom_slice, bloom_len - 4) {
            return Err(SstError::CorruptedBloom);
        }
        let bloom = BloomFilter::decode(bloom_body).ok_or(SstError::CorruptedBloom)?;

        let min_key = index.first().unwrap().first_key.clone();
        let max_key = index.last().unwrap().last_key.clone();
        let meta = SstMeta {
            level,
            entry_count,
            block_count: index.len(),
            file_size,
            max_lsn,
            min_key,
            max_key,
        };

        Ok(Self {
            mmap,
            _file: file,
            index,
            bloom,
            meta,
        })
    }

    pub fn meta(&self) -> &SstMeta {
        &self.meta
    }

    pub fn get(&self, key: &[u8]) -> Result<SstLookup, SstError> {
        let (lookup, _) = self.get_with_stats(key)?;
        Ok(lookup)
    }

    pub fn get_with_stats(&self, key: &[u8]) -> Result<(SstLookup, LookupStats), SstError> {
        self.get_at_with_stats(key, u64::MAX)
    }

    pub fn get_at_with_stats(
        &self,
        key: &[u8],
        snapshot_lsn: u64,
    ) -> Result<(SstLookup, LookupStats), SstError> {
        if key < self.meta.min_key.as_slice() || key > self.meta.max_key.as_slice() {
            return Ok((SstLookup::Missing, LookupStats::default()));
        }
        if !self.bloom.may_contain(key) {
            return Ok((
                SstLookup::Missing,
                LookupStats {
                    bloom_skipped: true,
                    blocks_read: 0,
                },
            ));
        }

        let pos = self
            .index
            .partition_point(|entry| entry.first_key.as_slice() <= key);
        if pos == 0 {
            return Ok((SstLookup::Missing, LookupStats::default()));
        }
        let block_meta = &self.index[pos - 1];
        if key > block_meta.last_key.as_slice() {
            return Ok((SstLookup::Missing, LookupStats::default()));
        }

        let start = block_meta.offset as usize;
        let end = start + block_meta.size as usize;
        let data = self.mmap.as_slice();
        if end > data.len() - FOOTER_LEN {
            return Err(SstError::CorruptedBlock {
                offset: block_meta.offset,
            });
        }
        let entries = decode_block(&data[start..end], block_meta.offset)?;
        let stats = LookupStats {
            bloom_skipped: false,
            blocks_read: 1,
        };
        for (ekey, elsn, entry) in entries {
            if ekey.as_slice() == key && elsn <= snapshot_lsn {
                let res = match entry {
                    Entry::Value(v) => SstLookup::Found(v),
                    Entry::Tombstone => SstLookup::Deleted,
                };
                return Ok((res, stats));
            }
        }
        Ok((SstLookup::Missing, stats))
    }

    pub fn iter_all(&self) -> Result<Vec<(Vec<u8>, u64, Entry)>, SstError> {
        let data = self.mmap.as_slice();
        let mut all = Vec::with_capacity(self.meta.entry_count as usize);
        for block_meta in &self.index {
            let start = block_meta.offset as usize;
            let end = start + block_meta.size as usize;
            if end > data.len() - FOOTER_LEN {
                return Err(SstError::CorruptedBlock {
                    offset: block_meta.offset,
                });
            }
            let entries = decode_block(&data[start..end], block_meta.offset)?;
            all.extend(entries);
        }
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_sst(name: &str) -> Vec<u8> {
        format!("/tmp/michi-sst-test-{}-{}.sst", name, std::process::id()).into_bytes()
    }

    fn cleanup(path: &[u8]) {
        let _ = std::fs::remove_file(String::from_utf8_lossy(path).as_ref());
    }

    #[test]
    fn write_read_sparse_index_and_bloom_skips() {
        let path = tmp_sst("basic");
        cleanup(&path);

        let mut entries = Vec::new();
        for i in 0..200u64 {
            let key = format!("key-{:04}", i * 2).into_bytes();
            let entry = if i % 10 == 0 {
                Entry::Tombstone
            } else {
                Entry::Value(format!("val-{:04}-padding-data", i).into_bytes())
            };
            entries.push((key, i + 1, entry));
        }

        let meta = SstBuilder::write_from_entries(&path, 0, 256, &entries).unwrap();
        assert!(meta.block_count > 5);
        assert_eq!(meta.entry_count, 200);
        assert_eq!(meta.max_lsn, 200);

        let reader = SstReader::open(&path).unwrap();
        assert_eq!(reader.meta(), &meta);

        for i in 0..200u64 {
            let key = format!("key-{:04}", i * 2).into_bytes();
            let (res, stats) = reader.get_with_stats(&key).unwrap();
            assert_eq!(stats.blocks_read, 1);
            if i % 10 == 0 {
                assert_eq!(res, SstLookup::Deleted);
            } else {
                assert_eq!(
                    res,
                    SstLookup::Found(format!("val-{:04}-padding-data", i).into_bytes())
                );
            }
        }

        let mut skipped = 0usize;
        for i in 0..199u64 {
            let absent = format!("key-{:04}", i * 2 + 1).into_bytes();
            let (res, stats) = reader.get_with_stats(&absent).unwrap();
            assert_eq!(res, SstLookup::Missing);
            if stats.bloom_skipped {
                skipped += 1;
            }
        }
        assert!(skipped > 180, "expected bloom skips, got {}", skipped);
        assert_eq!(reader.iter_all().unwrap(), entries);

        cleanup(&path);
    }

    #[test]
    fn corrupted_data_block_is_detected_by_crc() {
        let path = tmp_sst("corrupt");
        cleanup(&path);

        let entries = vec![
            (b"a".to_vec(), 1, Entry::Value(b"alpha".to_vec())),
            (b"b".to_vec(), 2, Entry::Value(b"beta".to_vec())),
        ];
        SstBuilder::write_from_entries(&path, 1, 256, &entries).unwrap();

        let mut raw = std::fs::read(String::from_utf8_lossy(&path).as_ref()).unwrap();
        raw[3] ^= 0x80;
        std::fs::write(String::from_utf8_lossy(&path).as_ref(), &raw).unwrap();

        let reader = SstReader::open(&path).unwrap();
        assert!(matches!(
            reader.get(b"a"),
            Err(SstError::CorruptedBlock { offset: 0 })
        ));
        assert!(matches!(
            reader.iter_all(),
            Err(SstError::CorruptedBlock { offset: 0 })
        ));

        cleanup(&path);
    }
}
