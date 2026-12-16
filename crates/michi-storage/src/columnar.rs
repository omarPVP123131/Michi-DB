use std::path::PathBuf;

use michi_rng::Pcg32;

use crate::compress::{DictColumn, EliasFano, LzBlock};
use crate::indexes::{HnswIndex, InvertedIndex, Metric, RTree2D};
use crate::lsm::{Lsm, LsmConfig};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtapRow {
    pub ts: u64,
    pub region: Vec<u8>,
    pub amount: i64,
    pub payload: Vec<u8>,
}

impl HtapRow {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(24 + self.region.len() + self.payload.len());
        out.extend_from_slice(&self.ts.to_le_bytes());
        out.extend_from_slice(&self.amount.to_le_bytes());
        out.extend_from_slice(&(self.region.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.region);
        out.extend_from_slice(&(self.payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode(raw: &[u8]) -> Result<Self, &'static str> {
        if raw.len() < 24 {
            return Err("htap row truncated");
        }
        let mut b8 = [0u8; 8];
        b8.copy_from_slice(&raw[0..8]);
        let ts = u64::from_le_bytes(b8);
        b8.copy_from_slice(&raw[8..16]);
        let amount = i64::from_le_bytes(b8);
        let mut b4 = [0u8; 4];
        b4.copy_from_slice(&raw[16..20]);
        let rlen = u32::from_le_bytes(b4) as usize;
        if 20 + rlen + 4 > raw.len() {
            return Err("htap row truncated region");
        }
        let region = raw[20..20 + rlen].to_vec();
        let plen_pos = 20 + rlen;
        b4.copy_from_slice(&raw[plen_pos..plen_pos + 4]);
        let plen = u32::from_le_bytes(b4) as usize;
        if plen_pos + 4 + plen != raw.len() {
            return Err("htap row truncated payload");
        }
        let payload = raw[plen_pos + 4..].to_vec();
        Ok(Self {
            ts,
            region,
            amount,
            payload,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanMetrics {
    pub cols_total: usize,
    pub cols_touched: usize,
}

#[derive(Clone, Debug)]
pub struct ColumnStats {
    pub rows: usize,
    pub sync_version: u64,
    pub ef_raw_bytes: usize,
    pub ef_comp_bytes: usize,
    pub dict_raw_bytes: usize,
    pub dict_comp_bytes: usize,
    pub lz_raw_bytes: usize,
    pub lz_comp_bytes: usize,
}

pub struct ColumnStore {
    sync_version: u64,
    rows: usize,
    ts_col: EliasFano,
    region_col: DictColumn,
    amount_lz: Vec<u8>,
    amount_raw_bytes: usize,
    payload_lz: Vec<u8>,
    payload_raw_bytes: usize,
}

impl Default for ColumnStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ColumnStore {
    pub fn new() -> Self {
        Self {
            sync_version: 0,
            rows: 0,
            ts_col: EliasFano::encode(&[]).unwrap(),
            region_col: DictColumn::encode(&[]),
            amount_lz: LzBlock::compress(&[]),
            amount_raw_bytes: 0,
            payload_lz: LzBlock::compress(&[]),
            payload_raw_bytes: 0,
        }
    }

    pub fn sync_from_rows(&mut self, rows: &[HtapRow]) -> Result<u64, &'static str> {
        let mut sorted: Vec<&HtapRow> = rows.iter().collect();
        sorted.sort_by_key(|r| r.ts);

        let ts_vals: Vec<u64> = sorted.iter().map(|r| r.ts).collect();
        let ts_col = EliasFano::encode(&ts_vals)?;

        let reg_refs: Vec<&[u8]> = sorted.iter().map(|r| r.region.as_slice()).collect();
        let region_col = DictColumn::encode(&reg_refs);

        let mut amount_raw = Vec::with_capacity(sorted.len() * 8);
        let mut payload_raw = Vec::new();
        for r in &sorted {
            amount_raw.extend_from_slice(&r.amount.to_le_bytes());
            payload_raw.extend_from_slice(&(r.payload.len() as u32).to_le_bytes());
            payload_raw.extend_from_slice(&r.payload);
        }

        self.amount_raw_bytes = amount_raw.len();
        self.payload_raw_bytes = payload_raw.len();
        self.amount_lz = LzBlock::compress(&amount_raw);
        self.payload_lz = LzBlock::compress(&payload_raw);
        self.ts_col = ts_col;
        self.region_col = region_col;
        self.rows = sorted.len();
        self.sync_version += 1;
        Ok(self.sync_version)
    }

    pub fn sync_from_lsm(&mut self, lsm: &Lsm) -> Result<u64, &'static str> {
        let pairs = lsm.scan().map_err(|_| "lsm scan failed during htap sync")?;
        let mut rows = Vec::with_capacity(pairs.len());
        for (_, v) in pairs {
            rows.push(HtapRow::decode(&v)?);
        }
        self.sync_from_rows(&rows)
    }

    pub fn stats(&self) -> ColumnStats {
        ColumnStats {
            rows: self.rows,
            sync_version: self.sync_version,
            ef_raw_bytes: self.rows * 8,
            ef_comp_bytes: self.ts_col.compressed_bytes(),
            dict_raw_bytes: self.region_col.raw_bytes(),
            dict_comp_bytes: self.region_col.compressed_bytes(),
            lz_raw_bytes: self.amount_raw_bytes + self.payload_raw_bytes,
            lz_comp_bytes: self.amount_lz.len() + self.payload_lz.len(),
        }
    }

    pub fn count_region(&self, region: &[u8]) -> (usize, ScanMetrics) {
        let cnt = self.region_col.count_eq(region);
        (
            cnt,
            ScanMetrics {
                cols_total: 4,
                cols_touched: 1,
            },
        )
    }

    pub fn count_ts_geq(&self, min_ts: u64) -> (usize, ScanMetrics) {
        let cnt = match self.ts_col.next_geq(min_ts) {
            Some((idx, _)) => self.rows - idx,
            None => 0,
        };
        (
            cnt,
            ScanMetrics {
                cols_total: 4,
                cols_touched: 1,
            },
        )
    }

    pub fn sum_amount_for_region(&self, region: &[u8]) -> Result<(i64, ScanMetrics), &'static str> {
        let metrics = ScanMetrics {
            cols_total: 4,
            cols_touched: 2,
        };
        let target_id = match self.region_col.lookup_id(region) {
            Some(id) => id,
            None => return Ok((0, metrics)),
        };
        let amount_raw = LzBlock::decompress(&self.amount_lz)?;
        if amount_raw.len() != self.rows * 8 {
            return Err("corrupt amount column length");
        }
        let mut sum = 0i64;
        let mut row_idx = 0usize;
        for (id, run) in self.region_col.iter_runs() {
            if id == target_id {
                for i in row_idx..(row_idx + run) {
                    let off = i * 8;
                    let mut b = [0u8; 8];
                    b.copy_from_slice(&amount_raw[off..off + 8]);
                    sum = sum.wrapping_add(i64::from_le_bytes(b));
                }
            }
            row_idx += run;
        }
        Ok((sum, metrics))
    }

    pub fn decode_payloads(&self) -> Result<(Vec<Vec<u8>>, ScanMetrics), &'static str> {
        let raw = LzBlock::decompress(&self.payload_lz)?;
        let mut out = Vec::with_capacity(self.rows);
        let mut pos = 0usize;
        while pos < raw.len() {
            if pos + 4 > raw.len() {
                return Err("corrupt payload column");
            }
            let mut b = [0u8; 4];
            b.copy_from_slice(&raw[pos..pos + 4]);
            let len = u32::from_le_bytes(b) as usize;
            pos += 4;
            if pos + len > raw.len() {
                return Err("corrupt payload entry");
            }
            out.push(raw[pos..pos + len].to_vec());
            pos += len;
        }
        Ok((
            out,
            ScanMetrics {
                cols_total: 4,
                cols_touched: 1,
            },
        ))
    }
}

pub struct HtapReport {
    pub seed: u64,
    pub rows: usize,
    pub sync_version: u64,
    pub ef_ratio: f64,
    pub dict_ratio: f64,
    pub lz_ratio: f64,
    pub projection_cols_touched: usize,
    pub projection_cols_total: usize,
    pub htap_agg_matches: bool,
    pub bm25_top_doc: u64,
    pub bm25_ok: bool,
    pub rtree_points: usize,
    pub rtree_mismatches: usize,
    pub hnsw_vectors: usize,
    pub hnsw_recall5: f64,
}

impl HtapReport {
    pub fn is_ok(&self) -> bool {
        self.rows == 1020
            && self.sync_version == 2
            && self.ef_ratio > 1.5
            && self.dict_ratio > 2.0
            && self.lz_ratio > 2.0
            && self.projection_cols_touched < self.projection_cols_total
            && self.htap_agg_matches
            && self.bm25_ok
            && self.rtree_mismatches == 0
            && self.hnsw_recall5 >= 0.90
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} rows={} sync_v={} ef_ratio={:.2}x dict_ratio={:.2}x lz_ratio={:.2}x projection={}/{} htap_agg_matches={} bm25_top={} rtree_pts={} rtree_mismatches={} hnsw_vecs={} hnsw_recall5={:.3}\n",
            self.seed,
            self.rows,
            self.sync_version,
            self.ef_ratio,
            self.dict_ratio,
            self.lz_ratio,
            self.projection_cols_touched,
            self.projection_cols_total,
            self.htap_agg_matches,
            self.bm25_top_doc,
            self.rtree_points,
            self.rtree_mismatches,
            self.hnsw_vectors,
            self.hnsw_recall5
        )
    }
}

pub fn selftest_htap(seed: u64) -> Result<HtapReport, &'static str> {
    let mut rng = Pcg32::new(seed, 1);
    let mut dir: PathBuf = std::env::temp_dir();
    dir.push(format!("michi-htap-selftest-{}-{}", std::process::id(), seed));
    let _ = std::fs::remove_dir_all(&dir);

    let cfg = LsmConfig {
        memtable_flush_bytes: 16 * 1024,
        seed,
        ..LsmConfig::default()
    };
    let mut lsm = Lsm::open(&dir, cfg).map_err(|_| "failed to open lsm for htap")?;

    let regions: [&[u8]; 4] = [b"us-east-1", b"eu-west-1", b"ap-south-1", b"sa-east-1"];
    let mut ts = 1_700_000_000u64;
    let mut expected_eu_sum = 0i64;
    let mut expected_rows = 0usize;

    for i in 0..1000usize {
        ts += 1 + (rng.next_u32() % 7) as u64;
        let region = regions[(i / 50) % regions.len()];
        let amount = ((rng.next_u32() % 500) as i64) - 100;
        if region == b"eu-west-1" {
            expected_eu_sum += amount;
        }
        let payload = format!(
            "order_service=checkout;region={};tier=gold;currency=USD;batch={}",
            String::from_utf8_lossy(region),
            i / 25
        )
        .into_bytes();
        let row = HtapRow {
            ts,
            region: region.to_vec(),
            amount,
            payload,
        };
        let key = format!("row:{:06}", i).into_bytes();
        lsm.put(key, row.encode()).map_err(|_| "lsm put failed")?;
        expected_rows += 1;
    }

    let mut store = ColumnStore::new();
    store.sync_from_lsm(&lsm)?;

    for i in 1000..1020usize {
        ts += 1 + (rng.next_u32() % 5) as u64;
        let region = b"eu-west-1";
        let amount = 42i64;
        expected_eu_sum += amount;
        let row = HtapRow {
            ts,
            region: region.to_vec(),
            amount,
            payload: b"order_service=checkout;region=eu-west-1;tier=gold;currency=USD;fresh=1"
                .to_vec(),
        };
        let key = format!("row:{:06}", i).into_bytes();
        lsm.put(key, row.encode()).map_err(|_| "lsm fresh put failed")?;
        expected_rows += 1;
    }

    let sync_version = store.sync_from_lsm(&lsm)?;
    let _ = std::fs::remove_dir_all(&dir);

    let stats = store.stats();
    let (eu_sum, metrics) = store.sum_amount_for_region(b"eu-west-1")?;
    let (recent_cnt, ts_metrics) = store.count_ts_geq(ts - 100);
    let (payloads, _) = store.decode_payloads()?;
    let htap_agg_matches = eu_sum == expected_eu_sum
        && stats.rows == expected_rows
        && payloads.len() == expected_rows
        && recent_cnt > 0
        && ts_metrics.cols_touched == 1;

    let mut fts = InvertedIndex::new();
    fts.insert(10, "columnar analytics engine elias fano compression");
    fts.insert(20, "raft consensus quorum leader election log replication");
    fts.insert(30, "htap columnar htap engine columnar compression htap");
    fts.insert(40, "vector hnsw nearest neighbor cosine distance");
    let bm25_hits = fts.search_bm25("htap columnar", 2);
    let bm25_top_doc = bm25_hits.first().map(|&(id, _)| id).unwrap_or(0);
    let bm25_ok = bm25_top_doc == 30 && bm25_hits.len() == 2 && bm25_hits[0].1 > bm25_hits[1].1;

    let mut rtree = RTree2D::new();
    let mut pts = Vec::with_capacity(500);
    for id in 0..500u64 {
        let x = (rng.next_u32() % 10_000) as f64 / 100.0;
        let y = (rng.next_u32() % 10_000) as f64 / 100.0;
        pts.push((id, x, y));
        rtree.insert_point(id, x, y);
    }
    let mut rtree_mismatches = 0usize;
    for _ in 0..30 {
        let x1 = (rng.next_u32() % 10_000) as f64 / 100.0;
        let x2 = (rng.next_u32() % 10_000) as f64 / 100.0;
        let y1 = (rng.next_u32() % 10_000) as f64 / 100.0;
        let y2 = (rng.next_u32() % 10_000) as f64 / 100.0;
        let (min_x, max_x) = (x1.min(x2), x1.max(x2));
        let (min_y, max_y) = (y1.min(y2), y1.max(y2));
        let got = rtree.query_bbox(min_x, min_y, max_x, max_y);
        let mut expected: Vec<u64> = pts
            .iter()
            .filter(|&&(_, x, y)| x >= min_x && x <= max_x && y >= min_y && y <= max_y)
            .map(|&(id, _, _)| id)
            .collect();
        expected.sort_unstable();
        if got != expected {
            rtree_mismatches += 1;
        }
    }

    let dim = 16usize;
    let mut hnsw = HnswIndex::new(dim, 16, 64, Metric::L2, seed ^ 0x5a5a);
    for id in 0..300u64 {
        let v: Vec<f32> = (0..dim)
            .map(|_| ((rng.next_u32() % 2000) as f32 / 1000.0) - 1.0)
            .collect();
        hnsw.insert(id, v)?;
    }
    let k = 5usize;
    let queries = 40usize;
    let mut hits = 0usize;
    for _ in 0..queries {
        let q: Vec<f32> = (0..dim)
            .map(|_| ((rng.next_u32() % 2000) as f32 / 1000.0) - 1.0)
            .collect();
        let approx = hnsw.search_knn(&q, k, 48);
        let exact = hnsw.brute_force_knn(&q, k);
        for (aid, _) in &approx {
            if exact.iter().any(|(eid, _)| eid == aid) {
                hits += 1;
            }
        }
    }
    let hnsw_recall5 = (hits as f64) / ((queries * k) as f64);

    let ef_ratio = (stats.ef_raw_bytes as f64) / (stats.ef_comp_bytes.max(1) as f64);
    let dict_ratio = (stats.dict_raw_bytes as f64) / (stats.dict_comp_bytes.max(1) as f64);
    let lz_ratio = (stats.lz_raw_bytes as f64) / (stats.lz_comp_bytes.max(1) as f64);

    Ok(HtapReport {
        seed,
        rows: stats.rows,
        sync_version,
        ef_ratio,
        dict_ratio,
        lz_ratio,
        projection_cols_touched: metrics.cols_touched,
        projection_cols_total: metrics.cols_total,
        htap_agg_matches,
        bm25_top_doc,
        bm25_ok,
        rtree_points: pts.len(),
        rtree_mismatches,
        hnsw_vectors: hnsw.len(),
        hnsw_recall5,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn htap_column_store_sync_and_projection() {
        let report = selftest_htap(42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
