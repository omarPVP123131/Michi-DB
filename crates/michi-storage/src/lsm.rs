use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use michi_rng::Pcg32;
use michi_wal::{crc32c, RawFile, ReplayMode, SysError, Wal, WalError, WalOp, WalStats, WriteBatch};

use crate::memtable::{MemLookup, MemTable};
use crate::skiplist::Entry;
use crate::sstable::{SstBuilder, SstError, SstLookup, SstReader};

const MANIFEST_MAGIC: [u8; 4] = *b"MMAN";
const MANIFEST_VERSION: u8 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LsmError {
    Wal(WalError),
    Sst(SstError),
    Sys(SysError),
    Io(String),
    CorruptedManifest,
}

#[derive(Clone, Copy, Debug)]
pub struct LsmConfig {
    pub memtable_flush_bytes: usize,
    pub block_size: usize,
    pub l0_compaction_trigger: usize,
    pub l1_max_bytes: usize,
    pub level_size_multiplier: usize,
    pub target_sst_bytes: usize,
    pub seed: u64,
}

impl Default for LsmConfig {
    fn default() -> Self {
        Self {
            memtable_flush_bytes: 4096,
            block_size: 512,
            l0_compaction_trigger: 4,
            l1_max_bytes: 16_384,
            level_size_multiplier: 4,
            target_sst_bytes: 8192,
            seed: 42,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LsmStats {
    pub flushes: u64,
    pub compactions: u64,
    pub tombstones_dropped: u64,
    pub bloom_skips: u64,
    pub block_reads: u64,
    pub levels: Vec<usize>,
    pub wal: WalStats,
}

struct TableHandle {
    id: u64,
    level: u8,
    path: PathBuf,
    reader: SstReader,
}

struct ManifestData {
    next_sst_id: u64,
    max_lsn: u64,
    tables: Vec<(u64, u8)>,
}

fn read_u32(data: &[u8], at: usize) -> u32 {
    let mut b = [0u8; 4];
    b.copy_from_slice(&data[at..at + 4]);
    u32::from_le_bytes(b)
}

fn read_u64(data: &[u8], at: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&data[at..at + 8]);
    u64::from_le_bytes(b)
}

fn encode_manifest(data: &ManifestData) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MANIFEST_MAGIC);
    out.push(MANIFEST_VERSION);
    out.extend_from_slice(&data.next_sst_id.to_le_bytes());
    out.extend_from_slice(&data.max_lsn.to_le_bytes());
    out.extend_from_slice(&(data.tables.len() as u32).to_le_bytes());
    for &(id, level) in &data.tables {
        out.extend_from_slice(&id.to_le_bytes());
        out.push(level);
    }
    let crc = crc32c(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

fn decode_manifest(raw: &[u8]) -> Result<ManifestData, LsmError> {
    if raw.len() < 29 {
        return Err(LsmError::CorruptedManifest);
    }
    let body_len = raw.len() - 4;
    let body = &raw[..body_len];
    if crc32c(body) != read_u32(raw, body_len) {
        return Err(LsmError::CorruptedManifest);
    }
    if body[0..4] != MANIFEST_MAGIC || body[4] != MANIFEST_VERSION {
        return Err(LsmError::CorruptedManifest);
    }
    let next_sst_id = read_u64(body, 5);
    let max_lsn = read_u64(body, 13);
    let count = read_u32(body, 21) as usize;
    let mut pos = 25usize;
    if pos + count * 9 != body.len() {
        return Err(LsmError::CorruptedManifest);
    }
    let mut tables = Vec::with_capacity(count);
    for _ in 0..count {
        let id = read_u64(body, pos);
        let level = body[pos + 8];
        pos += 9;
        tables.push((id, level));
    }
    Ok(ManifestData {
        next_sst_id,
        max_lsn,
        tables,
    })
}

fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

fn sst_path(dir: &Path, id: u64, level: u8) -> PathBuf {
    dir.join(format!("sst-{:06}-l{}.sst", id, level))
}

fn kway_merge(
    sources: Vec<Vec<(Vec<u8>, u64, Entry)>>,
    drop_tombstones: bool,
) -> (Vec<(Vec<u8>, u64, Entry)>, u64) {
    let mut cursors: Vec<(usize, Vec<(Vec<u8>, u64, Entry)>)> = sources
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(|s| (0usize, s))
        .collect();

    let mut merged: Vec<(Vec<u8>, u64, Entry)> = Vec::new();
    let mut last_key: Option<Vec<u8>> = None;
    let mut tombstones_dropped = 0u64;

    loop {
        let mut best: Option<usize> = None;
        for (idx, (pos, list)) in cursors.iter().enumerate() {
            if *pos >= list.len() {
                continue;
            }
            let (k, lsn, _) = &list[*pos];
            match best {
                None => best = Some(idx),
                Some(b) => {
                    let (bk, blsn, _) = &cursors[b].1[cursors[b].0];
                    let ord = k.cmp(bk).then_with(|| blsn.cmp(lsn));
                    if ord == Ordering::Less {
                        best = Some(idx);
                    }
                }
            }
        }
        let chosen = match best {
            Some(idx) => idx,
            None => break,
        };
        let pos = cursors[chosen].0;
        let (key, lsn, entry) = cursors[chosen].1[pos].clone();
        cursors[chosen].0 += 1;

        if last_key.as_deref() == Some(key.as_slice()) {
            continue;
        }
        last_key = Some(key.clone());
        if drop_tombstones && entry == Entry::Tombstone {
            tombstones_dropped += 1;
            continue;
        }
        merged.push((key, lsn, entry));
    }

    (merged, tombstones_dropped)
}

fn ranges_overlap(a_min: &[u8], a_max: &[u8], b_min: &[u8], b_max: &[u8]) -> bool {
    !(a_max < b_min || b_max < a_min)
}

pub struct Lsm {
    dir: PathBuf,
    config: LsmConfig,
    wal: Wal,
    memtable: MemTable,
    levels: Vec<Vec<TableHandle>>,
    next_sst_id: u64,
    max_lsn: u64,
    flushes: u64,
    compactions: u64,
    tombstones_dropped: u64,
    bloom_skips: u64,
    block_reads: u64,
}

impl Lsm {
    pub fn open(dir: &Path, config: LsmConfig) -> Result<Self, LsmError> {
        std::fs::create_dir_all(dir).map_err(|e| LsmError::Io(e.to_string()))?;

        let manifest_path = dir.join("MANIFEST");
        let mut next_sst_id = 1u64;
        let mut max_lsn = 0u64;
        let mut levels: Vec<Vec<TableHandle>> = vec![Vec::new()];

        if manifest_path.exists() {
            let raw = std::fs::read(&manifest_path).map_err(|e| LsmError::Io(e.to_string()))?;
            let manifest = decode_manifest(&raw)?;
            next_sst_id = manifest.next_sst_id;
            max_lsn = manifest.max_lsn;
            for (id, level) in manifest.tables {
                let path = sst_path(dir, id, level);
                let reader = SstReader::open(&path_bytes(&path)).map_err(LsmError::Sst)?;
                if reader.meta().max_lsn > max_lsn {
                    max_lsn = reader.meta().max_lsn;
                }
                let lvl = level as usize;
                while levels.len() <= lvl {
                    levels.push(Vec::new());
                }
                levels[lvl].push(TableHandle {
                    id,
                    level,
                    path,
                    reader,
                });
            }
            if !levels.is_empty() {
                levels[0].sort_by_key(|t| t.id);
            }
            for lvl in levels.iter_mut().skip(1) {
                lvl.sort_by(|a, b| a.reader.meta().min_key.cmp(&b.reader.meta().min_key));
            }
        }

        let wal_path = dir.join("wal.log");
        let (mut wal, replay) =
            Wal::open(&path_bytes(&wal_path), ReplayMode::TruncateTail).map_err(LsmError::Wal)?;
        let mut memtable = MemTable::new(config.seed);
        for record in replay.records {
            if record.lsn > max_lsn {
                max_lsn = record.lsn;
            }
            match record.op {
                WalOp::Put { key, value } => memtable.put(key, value, record.lsn),
                WalOp::Delete { key } => memtable.delete(key, record.lsn),
            }
        }
        wal.ensure_min_next_lsn(max_lsn.saturating_add(1));

        Ok(Self {
            dir: dir.to_path_buf(),
            config,
            wal,
            memtable,
            levels,
            next_sst_id,
            max_lsn,
            flushes: 0,
            compactions: 0,
            tombstones_dropped: 0,
            bloom_skips: 0,
            block_reads: 0,
        })
    }

    fn persist_manifest(&self) -> Result<(), LsmError> {
        let mut tables = Vec::new();
        for level in &self.levels {
            for handle in level {
                tables.push((handle.id, handle.level));
            }
        }
        let encoded = encode_manifest(&ManifestData {
            next_sst_id: self.next_sst_id,
            max_lsn: self.max_lsn,
            tables,
        });
        let tmp = self.dir.join("MANIFEST.tmp");
        let dst = self.dir.join("MANIFEST");
        {
            let file = RawFile::create(&path_bytes(&tmp)).map_err(LsmError::Sys)?;
            file.write_all(&encoded).map_err(LsmError::Sys)?;
            file.fsync().map_err(LsmError::Sys)?;
        }
        std::fs::rename(&tmp, &dst).map_err(|e| LsmError::Io(e.to_string()))?;
        Ok(())
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> Result<u64, LsmError> {
        let lsn = self
            .wal
            .append(WalOp::Put {
                key: key.clone(),
                value: value.clone(),
            })
            .map_err(LsmError::Wal)?;
        self.memtable.put(key, value, lsn);
        if lsn > self.max_lsn {
            self.max_lsn = lsn;
        }
        if self.memtable.approx_bytes() >= self.config.memtable_flush_bytes {
            self.flush()?;
        }
        Ok(lsn)
    }

    pub fn delete(&mut self, key: Vec<u8>) -> Result<u64, LsmError> {
        let lsn = self
            .wal
            .append(WalOp::Delete { key: key.clone() })
            .map_err(LsmError::Wal)?;
        self.memtable.delete(key, lsn);
        if lsn > self.max_lsn {
            self.max_lsn = lsn;
        }
        if self.memtable.approx_bytes() >= self.config.memtable_flush_bytes {
            self.flush()?;
        }
        Ok(lsn)
    }

    pub fn apply_batch(&mut self, batch: WriteBatch) -> Result<u64, LsmError> {
        let receipt = self.wal.append_batch(&batch).map_err(LsmError::Wal)?;
        let mut lsn = receipt.first_lsn;
        for op in batch.into_ops() {
            match op {
                WalOp::Put { key, value } => self.memtable.put(key, value, lsn),
                WalOp::Delete { key } => self.memtable.delete(key, lsn),
            }
            lsn += 1;
        }
        if receipt.last_lsn > self.max_lsn {
            self.max_lsn = receipt.last_lsn;
        }
        if self.memtable.approx_bytes() >= self.config.memtable_flush_bytes {
            self.flush()?;
        }
        Ok(receipt.last_lsn)
    }

    pub fn flush(&mut self) -> Result<(), LsmError> {
        let entries = self.memtable.all_latest();
        if entries.is_empty() {
            return Ok(());
        }
        let id = self.next_sst_id;
        self.next_sst_id += 1;
        let path = sst_path(&self.dir, id, 0);
        SstBuilder::write_from_entries(&path_bytes(&path), 0, self.config.block_size, &entries)
            .map_err(LsmError::Sst)?;
        let reader = SstReader::open(&path_bytes(&path)).map_err(LsmError::Sst)?;

        if self.levels.is_empty() {
            self.levels.push(Vec::new());
        }
        self.levels[0].push(TableHandle {
            id,
            level: 0,
            path,
            reader,
        });
        self.flushes += 1;

        self.persist_manifest()?;
        self.memtable = MemTable::new(self.config.seed.wrapping_add(self.flushes));
        self.wal.reset().map_err(LsmError::Wal)?;

        self.maybe_compact()?;
        Ok(())
    }

    fn has_deeper_tables(&self, level: usize) -> bool {
        self.levels.iter().skip(level + 1).any(|lvl| !lvl.is_empty())
    }

    fn maybe_compact(&mut self) -> Result<(), LsmError> {
        while !self.levels.is_empty() && self.levels[0].len() >= self.config.l0_compaction_trigger {
            self.compact_l0_to_l1()?;
        }

        let mut lvl = 1usize;
        while lvl < self.levels.len() {
            let max_bytes = self
                .config
                .l1_max_bytes
                .saturating_mul(self.config.level_size_multiplier.saturating_pow((lvl - 1) as u32));
            let level_bytes: u64 = self.levels[lvl]
                .iter()
                .map(|t| t.reader.meta().file_size)
                .sum();
            if level_bytes > max_bytes as u64 {
                self.compact_level_to_next(lvl)?;
            } else {
                lvl += 1;
            }
        }
        Ok(())
    }

    fn compact_l0_to_l1(&mut self) -> Result<(), LsmError> {
        if self.levels[0].is_empty() {
            return Ok(());
        }
        while self.levels.len() < 2 {
            self.levels.push(Vec::new());
        }

        let l0_tables = std::mem::take(&mut self.levels[0]);
        let mut min_k = l0_tables[0].reader.meta().min_key.clone();
        let mut max_k = l0_tables[0].reader.meta().max_key.clone();
        for t in &l0_tables {
            if t.reader.meta().min_key < min_k {
                min_k = t.reader.meta().min_key.clone();
            }
            if t.reader.meta().max_key > max_k {
                max_k = t.reader.meta().max_key.clone();
            }
        }

        let mut overlapping_l1 = Vec::new();
        let mut kept_l1 = Vec::new();
        for t in self.levels[1].drain(..) {
            if ranges_overlap(
                &min_k,
                &max_k,
                &t.reader.meta().min_key,
                &t.reader.meta().max_key,
            ) {
                overlapping_l1.push(t);
            } else {
                kept_l1.push(t);
            }
        }

        let mut sources = Vec::new();
        for t in l0_tables.iter().rev() {
            sources.push(t.reader.iter_all().map_err(LsmError::Sst)?);
        }
        for t in &overlapping_l1 {
            sources.push(t.reader.iter_all().map_err(LsmError::Sst)?);
        }

        let drop_tombstones = !self.has_deeper_tables(1);
        let (merged, dropped) = kway_merge(sources, drop_tombstones);
        self.tombstones_dropped += dropped;

        let new_tables = self.write_leveled_tables(1, &merged)?;
        kept_l1.extend(new_tables);
        kept_l1.sort_by(|a, b| a.reader.meta().min_key.cmp(&b.reader.meta().min_key));
        self.levels[1] = kept_l1;
        self.compactions += 1;

        self.persist_manifest()?;
        for t in l0_tables.into_iter().chain(overlapping_l1.into_iter()) {
            let _ = std::fs::remove_file(&t.path);
        }
        Ok(())
    }

    fn compact_level_to_next(&mut self, level: usize) -> Result<(), LsmError> {
        if self.levels[level].is_empty() {
            return Ok(());
        }
        let target = level + 1;
        while self.levels.len() <= target {
            self.levels.push(Vec::new());
        }

        let oldest_idx = self.levels[level]
            .iter()
            .enumerate()
            .min_by_key(|(_, t)| t.id)
            .map(|(i, _)| i)
            .unwrap();
        let picked = self.levels[level].remove(oldest_idx);
        let min_k = picked.reader.meta().min_key.clone();
        let max_k = picked.reader.meta().max_key.clone();

        let mut overlapping = Vec::new();
        let mut kept = Vec::new();
        for t in self.levels[target].drain(..) {
            if ranges_overlap(
                &min_k,
                &max_k,
                &t.reader.meta().min_key,
                &t.reader.meta().max_key,
            ) {
                overlapping.push(t);
            } else {
                kept.push(t);
            }
        }

        let mut sources = vec![picked.reader.iter_all().map_err(LsmError::Sst)?];
        for t in &overlapping {
            sources.push(t.reader.iter_all().map_err(LsmError::Sst)?);
        }

        let drop_tombstones = !self.has_deeper_tables(target);
        let (merged, dropped) = kway_merge(sources, drop_tombstones);
        self.tombstones_dropped += dropped;

        let new_tables = self.write_leveled_tables(target as u8, &merged)?;
        kept.extend(new_tables);
        kept.sort_by(|a, b| a.reader.meta().min_key.cmp(&b.reader.meta().min_key));
        self.levels[target] = kept;
        self.compactions += 1;

        self.persist_manifest()?;
        let _ = std::fs::remove_file(&picked.path);
        for t in overlapping {
            let _ = std::fs::remove_file(&t.path);
        }
        Ok(())
    }

    fn write_leveled_tables(
        &mut self,
        level: u8,
        entries: &[(Vec<u8>, u64, Entry)],
    ) -> Result<Vec<TableHandle>, LsmError> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut chunk: Vec<(Vec<u8>, u64, Entry)> = Vec::new();
        let mut chunk_bytes = 0usize;

        for (k, lsn, e) in entries {
            let entry_bytes = k.len()
                + match e {
                    Entry::Value(v) => v.len(),
                    Entry::Tombstone => 0,
                }
                + 16;
            let key_differs = chunk
                .last()
                .map(|(pk, _, _)| pk.as_slice() != k.as_slice())
                .unwrap_or(false);
            if !chunk.is_empty() && chunk_bytes >= self.config.target_sst_bytes && key_differs {
                out.push(self.emit_table(level, &chunk)?);
                chunk.clear();
                chunk_bytes = 0;
            }
            chunk.push((k.clone(), *lsn, e.clone()));
            chunk_bytes += entry_bytes;
        }
        if !chunk.is_empty() {
            out.push(self.emit_table(level, &chunk)?);
        }
        Ok(out)
    }

    fn emit_table(
        &mut self,
        level: u8,
        entries: &[(Vec<u8>, u64, Entry)],
    ) -> Result<TableHandle, LsmError> {
        let id = self.next_sst_id;
        self.next_sst_id += 1;
        let path = sst_path(&self.dir, id, level);
        SstBuilder::write_from_entries(&path_bytes(&path), level, self.config.block_size, entries)
            .map_err(LsmError::Sst)?;
        let reader = SstReader::open(&path_bytes(&path)).map_err(LsmError::Sst)?;
        Ok(TableHandle {
            id,
            level,
            path,
            reader,
        })
    }

    pub fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, LsmError> {
        match self.memtable.get(key) {
            MemLookup::Found(v) => return Ok(Some(v)),
            MemLookup::Deleted => return Ok(None),
            MemLookup::Missing => {}
        }

        if let Some(l0) = self.levels.first() {
            for handle in l0.iter().rev() {
                let (res, stats) = handle
                    .reader
                    .get_with_stats(key)
                    .map_err(LsmError::Sst)?;
                if stats.bloom_skipped {
                    self.bloom_skips += 1;
                }
                self.block_reads += stats.blocks_read;
                match res {
                    SstLookup::Found(v) => return Ok(Some(v)),
                    SstLookup::Deleted => return Ok(None),
                    SstLookup::Missing => {}
                }
            }
        }

        for level in self.levels.iter().skip(1) {
            let pos = level.partition_point(|t| t.reader.meta().min_key.as_slice() <= key);
            if pos == 0 {
                continue;
            }
            let handle = &level[pos - 1];
            if key > handle.reader.meta().max_key.as_slice() {
                continue;
            }
            let (res, stats) = handle
                .reader
                .get_with_stats(key)
                .map_err(LsmError::Sst)?;
            if stats.bloom_skipped {
                self.bloom_skips += 1;
            }
            self.block_reads += stats.blocks_read;
            match res {
                SstLookup::Found(v) => return Ok(Some(v)),
                SstLookup::Deleted => return Ok(None),
                SstLookup::Missing => {}
            }
        }

        Ok(None)
    }

    pub fn scan(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>, LsmError> {
        let mut sources = Vec::new();
        let mem = self.memtable.all_latest();
        if !mem.is_empty() {
            sources.push(mem);
        }
        if let Some(l0) = self.levels.first() {
            for handle in l0.iter().rev() {
                sources.push(handle.reader.iter_all().map_err(LsmError::Sst)?);
            }
        }
        for level in self.levels.iter().skip(1) {
            for handle in level {
                sources.push(handle.reader.iter_all().map_err(LsmError::Sst)?);
            }
        }
        let (merged, _) = kway_merge(sources, true);
        let mut live = Vec::with_capacity(merged.len());
        for (k, _, e) in merged {
            if let Entry::Value(v) = e {
                live.push((k, v));
            }
        }
        Ok(live)
    }

    pub fn stats(&self) -> LsmStats {
        LsmStats {
            flushes: self.flushes,
            compactions: self.compactions,
            tombstones_dropped: self.tombstones_dropped,
            bloom_skips: self.bloom_skips,
            block_reads: self.block_reads,
            levels: self.levels.iter().map(|l| l.len()).collect(),
            wal: self.wal.stats(),
        }
    }

    pub fn sst_paths(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for lvl in &self.levels {
            for t in lvl {
                out.push(t.path.clone());
            }
        }
        out
    }
}

pub struct LsmSelftestReport {
    pub seed: u64,
    pub ops: usize,
    pub flushes: u64,
    pub compactions: u64,
    pub levels: Vec<usize>,
    pub bloom_skips: u64,
    pub tombstones_dropped: u64,
    pub live_keys: usize,
    pub corruption_caught: bool,
    pub verified: bool,
}

impl LsmSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.verified
            && self.flushes >= 4
            && self.compactions >= 1
            && self.bloom_skips > 0
            && self.corruption_caught
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} ops={} flushes={} compactions={} levels={:?} bloom_skips={} tombstones_dropped={} live_keys={} corruption_caught={} verified={}\n",
            self.seed,
            self.ops,
            self.flushes,
            self.compactions,
            self.levels,
            self.bloom_skips,
            self.tombstones_dropped,
            self.live_keys,
            self.corruption_caught,
            self.verified
        )
    }
}

pub fn selftest_lsm(dir: &Path, seed: u64, ops: usize) -> Result<LsmSelftestReport, LsmError> {
    let _ = std::fs::remove_dir_all(dir);
    let config = LsmConfig {
        memtable_flush_bytes: 2048,
        block_size: 256,
        l0_compaction_trigger: 3,
        l1_max_bytes: 4096,
        level_size_multiplier: 2,
        target_sst_bytes: 2048,
        seed,
    };

    let mut rng = Pcg32::new(seed, 0x4c53_4d5f_5445_5354);
    let mut reference: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut touched: Vec<Vec<u8>> = Vec::new();

    let (flushes, compactions, tombstones_dropped, levels);
    {
        let mut lsm = Lsm::open(dir, config)?;
        for step in 0..ops {
            let key = format!("k{:04}", rng.below(180)).into_bytes();
            touched.push(key.clone());
            if rng.below(4) == 0 {
                reference.remove(&key);
                lsm.delete(key)?;
            } else {
                let value = format!("val-{}-{:016x}", step, rng.next_u64()).into_bytes();
                reference.insert(key.clone(), value.clone());
                lsm.put(key, value)?;
            }
        }
        let s = lsm.stats();
        flushes = s.flushes;
        compactions = s.compactions;
        tombstones_dropped = s.tombstones_dropped;
        levels = s.levels;
    }

    let (verified, bloom_skips, live_keys, sample_sst);
    {
        let mut lsm = Lsm::open(dir, config)?;
        let expected_scan: Vec<(Vec<u8>, Vec<u8>)> =
            reference.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let actual_scan = lsm.scan()?;
        let mut all_ok = actual_scan == expected_scan;
        for key in &touched {
            if lsm.get(key)? != reference.get(key).cloned() {
                all_ok = false;
            }
        }
        for absent_id in 0..200u64 {
            let absent = format!("k{:04}", 500 + absent_id).into_bytes();
            if lsm.get(&absent)?.is_some() {
                all_ok = false;
            }
            let inner_absent = format!("k{:04}-miss", absent_id % 150).into_bytes();
            if lsm.get(&inner_absent)?.is_some() {
                all_ok = false;
            }
        }
        verified = all_ok;
        bloom_skips = lsm.stats().bloom_skips;
        live_keys = actual_scan.len();
        sample_sst = lsm.sst_paths().into_iter().next();
    }

    let corruption_caught = match sample_sst {
        Some(sst_file) => {
            let mut raw = std::fs::read(&sst_file).map_err(|e| LsmError::Io(e.to_string()))?;
            raw[2] ^= 0x40;
            std::fs::write(&sst_file, &raw).map_err(|e| LsmError::Io(e.to_string()))?;
            let reader = SstReader::open(&path_bytes(&sst_file)).map_err(LsmError::Sst)?;
            matches!(reader.iter_all(), Err(SstError::CorruptedBlock { .. }))
        }
        None => false,
    };

    let _ = std::fs::remove_dir_all(dir);

    Ok(LsmSelftestReport {
        seed,
        ops,
        flushes,
        compactions,
        levels,
        bloom_skips,
        tombstones_dropped,
        live_keys,
        corruption_caught,
        verified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        PathBuf::from(format!(
            "/tmp/michi-lsm-test-{}-{}",
            name,
            std::process::id()
        ))
    }

    #[test]
    fn flush_compaction_reopen_and_tombstone_reclamation() {
        let dir = tmp_dir("basic");
        let _ = std::fs::remove_dir_all(&dir);
        let config = LsmConfig {
            memtable_flush_bytes: 512,
            block_size: 128,
            l0_compaction_trigger: 3,
            l1_max_bytes: 2048,
            level_size_multiplier: 2,
            target_sst_bytes: 1024,
            seed: 7,
        };

        {
            let mut lsm = Lsm::open(&dir, config).unwrap();
            for i in 0..80u64 {
                lsm.put(
                    format!("k{:03}", i).into_bytes(),
                    format!("v1-{:03}", i).into_bytes(),
                )
                .unwrap();
            }
            for i in 0..40u64 {
                lsm.delete(format!("k{:03}", i).into_bytes()).unwrap();
            }
            for i in 40..60u64 {
                lsm.put(
                    format!("k{:03}", i).into_bytes(),
                    format!("v2-{:03}", i).into_bytes(),
                )
                .unwrap();
            }
            lsm.flush().unwrap();
            let stats = lsm.stats();
            assert!(stats.flushes >= 3);
            assert!(stats.compactions >= 1);
        }

        {
            let mut lsm = Lsm::open(&dir, config).unwrap();
            for i in 0..40u64 {
                assert_eq!(lsm.get(format!("k{:03}", i).as_bytes()).unwrap(), None);
            }
            for i in 40..60u64 {
                assert_eq!(
                    lsm.get(format!("k{:03}", i).as_bytes()).unwrap(),
                    Some(format!("v2-{:03}", i).into_bytes())
                );
            }
            for i in 60..80u64 {
                assert_eq!(
                    lsm.get(format!("k{:03}", i).as_bytes()).unwrap(),
                    Some(format!("v1-{:03}", i).into_bytes())
                );
            }
            assert_eq!(lsm.scan().unwrap().len(), 40);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn selftest_lsm_exercises_multilevel_compaction_and_corruption() {
        let dir = tmp_dir("selftest");
        let report = selftest_lsm(&dir, 42, 600).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
