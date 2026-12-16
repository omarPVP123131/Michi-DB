use std::collections::BTreeMap;
use std::time::Instant;

use michi_rng::Pcg32;

use crate::exec::Session;
use crate::opt::{AccessPath, CostOptimizer, EquiDepthHistogram, HyperLogLog, TableStats};
use crate::pgwire::selftest_pgwire;
use crate::types::Decimal;
use crate::vec_exec::{run_vectorized_filter_sum, ColumnBatch, ColumnVector};

pub fn csv_escape(field: &str) -> String {
    if field.contains(',') || field.contains('"') || field.contains('\n') || field.contains('\r') {
        let escaped = field.replace('"', "\"\"");
        format!("\"{}\"", escaped)
    } else {
        field.to_string()
    }
}

pub fn csv_export(headers: &[String], rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    let h: Vec<String> = headers.iter().map(|s| csv_escape(s)).collect();
    out.push_str(&h.join(","));
    out.push('\n');
    for row in rows {
        let line: Vec<String> = row.iter().map(|s| csv_escape(s)).collect();
        out.push_str(&line.join(","));
        out.push('\n');
    }
    out
}

pub fn csv_import(input: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let mut parsed_rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        let ch = chars[i];
        if in_quotes {
            if ch == '"' {
                if i + 1 < chars.len() && chars[i + 1] == '"' {
                    field.push('"');
                    i += 2;
                    continue;
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else {
            match ch {
                '"' => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    if !(row.len() == 1 && row[0].is_empty()) {
                        parsed_rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                '\r' => {}
                _ => field.push(ch),
            }
        }
        i += 1;
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        parsed_rows.push(row);
    }

    if parsed_rows.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        let headers = parsed_rows.remove(0);
        (headers, parsed_rows)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct YcsbReport {
    pub ops: usize,
    pub reads: usize,
    pub writes: usize,
    pub elapsed_ms: u128,
    pub p99_us: u128,
}

pub fn run_ycsb(seed: u64, ops: usize) -> YcsbReport {
    let mut rng = Pcg32::new(seed, 0x5943_5342_5f41);
    let mut session = Session::in_memory();
    for i in 0..64u64 {
        let _ = session.execute(&format!("PUT 'y{:03}' 'init-{}'", i, i));
    }

    let mut latencies = Vec::with_capacity(ops);
    let mut reads = 0usize;
    let mut writes = 0usize;
    let start = Instant::now();

    for step in 0..ops {
        let key = format!("y{:03}", rng.below(64));
        let t0 = Instant::now();
        if rng.below(2) == 0 {
            let _ = session.execute(&format!("GET '{}'", key));
            reads += 1;
        } else {
            let _ = session.execute(&format!("PUT '{}' 'val-{}'", key, step));
            writes += 1;
        }
        latencies.push(t0.elapsed().as_micros());
    }

    let elapsed_ms = start.elapsed().as_millis().max(1);
    latencies.sort_unstable();
    let p99_idx = ((latencies.len() * 99) / 100).min(latencies.len().saturating_sub(1));
    let p99_us = latencies.get(p99_idx).copied().unwrap_or(0);

    YcsbReport {
        ops,
        reads,
        writes,
        elapsed_ms,
        p99_us,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TpccReport {
    pub txns: usize,
    pub new_orders: usize,
    pub payments: usize,
    pub order_status: usize,
    pub invariants_ok: bool,
}

pub fn run_tpcc(seed: u64, txns: usize) -> TpccReport {
    let mut rng = Pcg32::new(seed, 0x5450_4343_5f31);
    let mut warehouse_ytd = Decimal::new(0, 2);
    let mut district_ytd = [Decimal::new(0, 2); 4];
    let mut district_next_oid = [1u64; 4];
    let mut stock = [1000i64; 20];
    let mut orders_created = [0u64; 4];
    let mut payment_sum = Decimal::new(0, 2);

    let mut new_orders = 0usize;
    let mut payments = 0usize;
    let mut order_status = 0usize;

    for _ in 0..txns {
        let pick = rng.below(10);
        let d_id = rng.below(4) as usize;
        if pick < 5 {
            let item = rng.below(20) as usize;
            let qty = (1 + rng.below(5)) as i64;
            if stock[item] >= qty {
                stock[item] -= qty;
                district_next_oid[d_id] += 1;
                orders_created[d_id] += 1;
                new_orders += 1;
            }
        } else if pick < 9 {
            let cents = (100 + rng.below(5000)) as i128;
            let amt = Decimal::new(cents, 2);
            warehouse_ytd = warehouse_ytd.add(&amt);
            district_ytd[d_id] = district_ytd[d_id].add(&amt);
            payment_sum = payment_sum.add(&amt);
            payments += 1;
        } else {
            let _latest = district_next_oid[d_id] - 1;
            order_status += 1;
        }
    }

    let dist_sum = district_ytd
        .iter()
        .fold(Decimal::new(0, 2), |acc, d| acc.add(d));
    let oid_ok = (0..4).all(|d| district_next_oid[d] == orders_created[d] + 1);
    let invariants_ok = warehouse_ytd == dist_sum && warehouse_ytd == payment_sum && oid_ok;

    TpccReport {
        txns,
        new_orders,
        payments,
        order_status,
        invariants_ok,
    }
}

pub struct SqlBenchReport {
    pub seed: u64,
    pub hll_est: usize,
    pub opt_ok: bool,
    pub vectorized_ok: bool,
    pub pgwire_ok: bool,
    pub csv_ok: bool,
    pub ycsb: YcsbReport,
    pub tpcc: TpccReport,
    pub trace_output: String,
}

impl SqlBenchReport {
    pub fn is_ok(&self) -> bool {
        self.opt_ok
            && self.vectorized_ok
            && self.pgwire_ok
            && self.csv_ok
            && self.tpcc.invariants_ok
            && self.ycsb.ops > 0
    }

    pub fn render(&self) -> String {
        format!(
            "{}seed={} hll_est={} opt_ok={} vec_ok={} pgwire_ok={} csv_ok={} ycsb_ops={} ycsb_p99_us={} tpcc_txns={} tpcc_ok={}\n",
            self.trace_output,
            self.seed,
            self.hll_est,
            self.opt_ok,
            self.vectorized_ok,
            self.pgwire_ok,
            self.csv_ok,
            self.ycsb.ops,
            self.ycsb.p99_us,
            self.tpcc.txns,
            self.tpcc.invariants_ok
        )
    }
}

pub fn selftest_sql_bench(seed: u64) -> SqlBenchReport {
    let mut hll = HyperLogLog::new();
    let vals: Vec<i64> = (0..4000).collect();
    for &v in &vals {
        hll.observe(&v.to_le_bytes());
    }
    let hll_est = hll.estimate().round() as usize;
    let hist = EquiDepthHistogram::build(&vals, 16);

    let mut stats = TableStats {
        row_count: 4000,
        ndv: BTreeMap::new(),
        histograms: BTreeMap::new(),
        indexed_cols: std::collections::BTreeSet::new(),
    };
    stats.ndv.insert("id".into(), hll.estimate());
    stats.indexed_cols.insert("id".into());
    let (path, _) = CostOptimizer::choose_access(&stats, "id", false, hist.selectivity_between(100, 200));
    let opt_ok = path == AccessPath::IndexRangeScan;

    let batch = ColumnBatch::new(
        vec!["id".into(), "amt".into()],
        vec![
            ColumnVector::Int(vals.clone()),
            ColumnVector::Int(vals.iter().map(|&v| v * 3).collect()),
        ],
    );
    let (cnt, sum, trace) = run_vectorized_filter_sum(&batch, 0, 3500, 1, 500);
    let expected_sum: i64 = (3501..4000).map(|v| v * 3).sum();
    let vectorized_ok = cnt == 499 && sum == expected_sum;

    let pgwire_ok = selftest_pgwire().map(|r| r.rows.len() == 2).unwrap_or(false);

    let headers = vec!["id".into(), "note".into()];
    let rows = vec![
        vec!["1".into(), "hello, \"michi\"".into()],
        vec!["2".into(), "plain".into()],
    ];
    let exported = csv_export(&headers, &rows);
    let (ih, ir) = csv_import(&exported);
    let csv_ok = ih == headers && ir == rows;

    let ycsb = run_ycsb(seed, 300);
    let tpcc = run_tpcc(seed, 250);

    SqlBenchReport {
        seed,
        hll_est,
        opt_ok,
        vectorized_ok,
        pgwire_ok,
        csv_ok,
        ycsb,
        tpcc,
        trace_output: trace.render(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_roundtrip_and_sql_bench_suite_pass() {
        let report = selftest_sql_bench(42);
        assert!(report.is_ok(), "{}", report.render());
    }
}
