use std::collections::{BTreeMap, BTreeSet};

use michi_wal::xxhash64;

const HLL_P: u32 = 10;
const HLL_M: usize = 1 << HLL_P;

#[derive(Clone, Debug)]
pub struct HyperLogLog {
    regs: [u8; HLL_M],
}

impl HyperLogLog {
    pub fn new() -> Self {
        Self { regs: [0u8; HLL_M] }
    }

    pub fn observe(&mut self, data: &[u8]) {
        let h = xxhash64(data, 0x484c_4c5f_5332);
        let idx = (h >> (64 - HLL_P)) as usize;
        let w = (h << HLL_P) | (1u64 << (HLL_P - 1));
        let rho = (w.leading_zeros() + 1) as u8;
        if rho > self.regs[idx] {
            self.regs[idx] = rho;
        }
    }

    pub fn estimate(&self) -> f64 {
        let m = HLL_M as f64;
        let alpha = 0.7213 / (1.0 + 1.079 / m);
        let mut sum = 0.0f64;
        let mut zeros = 0usize;
        for &r in &self.regs {
            sum += 2.0f64.powi(-(r as i32));
            if r == 0 {
                zeros += 1;
            }
        }
        let raw = alpha * m * m / sum;
        if raw <= 2.5 * m && zeros > 0 {
            m * (m / (zeros as f64)).ln()
        } else {
            raw
        }
    }
}

impl Default for HyperLogLog {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug)]
pub struct EquiDepthHistogram {
    bounds: Vec<i64>,
    total: usize,
}

impl EquiDepthHistogram {
    pub fn build(values: &[i64], buckets: usize) -> Self {
        let mut sorted = values.to_vec();
        sorted.sort_unstable();
        let total = sorted.len();
        if total == 0 {
            return Self {
                bounds: Vec::new(),
                total: 0,
            };
        }
        let b = buckets.clamp(1, total);
        let mut bounds = Vec::with_capacity(b + 1);
        for i in 0..=b {
            let idx = ((i * (total - 1)) / b).min(total - 1);
            bounds.push(sorted[idx]);
        }
        Self { bounds, total }
    }

    pub fn selectivity_le(&self, val: i64) -> f64 {
        if self.total == 0 || self.bounds.len() < 2 {
            return 0.5;
        }
        let b = self.bounds.len() - 1;
        if val < self.bounds[0] {
            return 0.0;
        }
        if val >= self.bounds[b] {
            return 1.0;
        }
        for i in 0..b {
            let lo = self.bounds[i];
            let hi = self.bounds[i + 1];
            if val <= hi {
                let frac = if hi == lo {
                    1.0
                } else {
                    ((val - lo) as f64) / ((hi - lo) as f64)
                };
                return ((i as f64) + frac) / (b as f64);
            }
        }
        1.0
    }

    pub fn selectivity_gt(&self, val: i64) -> f64 {
        (1.0 - self.selectivity_le(val)).clamp(0.0, 1.0)
    }

    pub fn selectivity_between(&self, lo: i64, hi: i64) -> f64 {
        if hi < lo {
            return 0.0;
        }
        (self.selectivity_le(hi) - self.selectivity_le(lo.saturating_sub(1))).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug, Default)]
pub struct TableStats {
    pub row_count: usize,
    pub ndv: BTreeMap<String, f64>,
    pub histograms: BTreeMap<String, EquiDepthHistogram>,
    pub indexed_cols: BTreeSet<String>,
}

impl TableStats {
    pub fn equality_selectivity(&self, col: &str) -> f64 {
        match self.ndv.get(col) {
            Some(&n) if n >= 1.0 => (1.0 / n).clamp(0.0001, 1.0),
            _ => 0.1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessPath {
    IndexPointLookup,
    IndexRangeScan,
    FullTableScan,
}

pub struct CostOptimizer;

impl CostOptimizer {
    pub fn choose_access(
        stats: &TableStats,
        col: &str,
        is_equality: bool,
        selectivity: f64,
    ) -> (AccessPath, f64) {
        let rows = stats.row_count.max(1) as f64;
        let full_cost = rows * 1.0;
        if !stats.indexed_cols.contains(col) {
            return (AccessPath::FullTableScan, full_cost);
        }
        if is_equality {
            let est_rows = (rows * selectivity).max(1.0);
            let idx_cost = rows.log2().max(1.0) * 2.0 + est_rows * 2.5;
            if idx_cost < full_cost {
                return (AccessPath::IndexPointLookup, idx_cost);
            }
        } else {
            let est_rows = (rows * selectivity).max(1.0);
            let range_cost = rows.log2().max(1.0) * 2.0 + est_rows * 2.2;
            if range_cost < full_cost {
                return (AccessPath::IndexRangeScan, range_cost);
            }
        }
        (AccessPath::FullTableScan, full_cost)
    }

    pub fn choose_join_order(
        tables: &[(&str, f64)],
        join_selectivity: f64,
    ) -> (Vec<String>, f64) {
        let mut remaining: Vec<(String, f64)> =
            tables.iter().map(|&(n, r)| (n.to_string(), r)).collect();
        remaining.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut order = Vec::with_capacity(remaining.len());
        let mut total_cost = 0.0f64;
        let mut current_rows = 0.0f64;
        for (idx, (name, rows)) in remaining.into_iter().enumerate() {
            if idx == 0 {
                current_rows = rows;
                total_cost += rows;
            } else {
                let probe_cost = current_rows + rows;
                current_rows = (current_rows * rows * join_selectivity).max(1.0);
                total_cost += probe_cost + current_rows;
            }
            order.push(name);
        }
        (order, total_cost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hll_estimates_cardinality_within_ten_percent() {
        let mut hll = HyperLogLog::new();
        for i in 0..5000u64 {
            let s = format!("item-{:06}", i);
            hll.observe(s.as_bytes());
            hll.observe(s.as_bytes());
        }
        let est = hll.estimate();
        let err = (est - 5000.0).abs() / 5000.0;
        assert!(err < 0.10, "HLL estimate={} error={}", est, err);
    }

    #[test]
    fn histogram_and_cost_optimizer_pick_lowest_cost_plan() {
        let vals: Vec<i64> = (0..10_000).collect();
        let hist = EquiDepthHistogram::build(&vals, 16);
        let sel_small = hist.selectivity_between(100, 199);
        let sel_big = hist.selectivity_gt(1000);
        assert!(sel_small > 0.005 && sel_small < 0.03);
        assert!(sel_big > 0.85 && sel_big < 0.95);

        let mut stats = TableStats {
            row_count: 10_000,
            ndv: BTreeMap::new(),
            histograms: BTreeMap::new(),
            indexed_cols: BTreeSet::new(),
        };
        stats.ndv.insert("id".to_string(), 10_000.0);
        stats.indexed_cols.insert("id".to_string());

        let (p1, _) = CostOptimizer::choose_access(&stats, "id", true, 0.0001);
        assert_eq!(p1, AccessPath::IndexPointLookup);
        let (p2, _) = CostOptimizer::choose_access(&stats, "id", false, sel_small);
        assert_eq!(p2, AccessPath::IndexRangeScan);
        let (p3, _) = CostOptimizer::choose_access(&stats, "id", false, sel_big);
        assert_eq!(p3, AccessPath::FullTableScan);

        let (order, _) = CostOptimizer::choose_join_order(
            &[("orders", 100_000.0), ("regions", 10.0), ("users", 1_000.0)],
            0.001,
        );
        assert_eq!(order, vec!["regions", "users", "orders"]);
    }
}
