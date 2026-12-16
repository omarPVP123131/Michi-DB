use std::time::Instant;

use crate::types::Decimal;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColumnVector {
    Int(Vec<i64>),
    Text(Vec<String>),
    Bool(Vec<bool>),
}

impl ColumnVector {
    pub fn len(&self) -> usize {
        match self {
            ColumnVector::Int(v) => v.len(),
            ColumnVector::Text(v) => v.len(),
            ColumnVector::Bool(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Clone, Debug)]
pub struct ColumnBatch {
    pub names: Vec<String>,
    pub columns: Vec<ColumnVector>,
    pub len: usize,
}

impl ColumnBatch {
    pub fn new(names: Vec<String>, columns: Vec<ColumnVector>) -> Self {
        let len = columns.first().map(|c| c.len()).unwrap_or(0);
        Self {
            names,
            columns,
            len,
        }
    }

    pub fn filter_int_gt(&self, col_idx: usize, threshold: i64) -> Vec<usize> {
        let mut sel = Vec::new();
        if let Some(ColumnVector::Int(vals)) = self.columns.get(col_idx) {
            for (i, &v) in vals.iter().enumerate() {
                if v > threshold {
                    sel.push(i);
                }
            }
        }
        sel
    }

    pub fn filter_int_eq(&self, col_idx: usize, target: i64) -> Vec<usize> {
        let mut sel = Vec::new();
        if let Some(ColumnVector::Int(vals)) = self.columns.get(col_idx) {
            for (i, &v) in vals.iter().enumerate() {
                if v == target {
                    sel.push(i);
                }
            }
        }
        sel
    }

    pub fn sum_int(&self, col_idx: usize, sel: &[usize]) -> i64 {
        match self.columns.get(col_idx) {
            Some(ColumnVector::Int(vals)) => sel.iter().map(|&i| vals[i]).sum(),
            _ => 0,
        }
    }

    pub fn avg_int(&self, col_idx: usize, sel: &[usize]) -> Option<Decimal> {
        if sel.is_empty() {
            return None;
        }
        let sum = self.sum_int(col_idx, sel);
        Decimal::from_i64(sum).div_scaled(&Decimal::from_i64(sel.len() as i64), 2)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceNode {
    pub operator: String,
    pub est_rows: usize,
    pub actual_rows: usize,
    pub elapsed_us: u128,
}

#[derive(Clone, Debug, Default)]
pub struct ExplainTrace {
    pub nodes: Vec<TraceNode>,
}

impl ExplainTrace {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, operator: impl Into<String>, est_rows: usize, actual_rows: usize, elapsed_us: u128) {
        self.nodes.push(TraceNode {
            operator: operator.into(),
            est_rows,
            actual_rows,
            elapsed_us,
        });
    }

    pub fn render(&self) -> String {
        let mut out = String::from("EXPLAIN (ANALYZE, TRACE)\n");
        for (depth, node) in self.nodes.iter().enumerate() {
            let indent = "  ".repeat(depth);
            out.push_str(&format!(
                "{}{} (est_rows={}, actual_rows={}, time={}us)\n",
                indent, node.operator, node.est_rows, node.actual_rows, node.elapsed_us
            ));
        }
        out
    }
}

pub fn run_vectorized_filter_sum(
    batch: &ColumnBatch,
    filter_col: usize,
    threshold: i64,
    sum_col: usize,
    est_rows: usize,
) -> (usize, i64, ExplainTrace) {
    let mut trace = ExplainTrace::new();
    let t0 = Instant::now();
    let sel = batch.filter_int_gt(filter_col, threshold);
    let filter_us = t0.elapsed().as_micros();

    let t1 = Instant::now();
    let total = batch.sum_int(sum_col, &sel);
    let agg_us = t1.elapsed().as_micros();

    trace.record("VectorizedAggregate SUM", 1, 1, agg_us);
    trace.record(
        format!("VectorizedFilter col[{}] > {}", filter_col, threshold),
        est_rows,
        sel.len(),
        filter_us,
    );
    trace.record("ColumnBatchScan", batch.len, batch.len, 0);

    (sel.len(), total, trace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectorized_execution_matches_row_by_row_evaluator() {
        let ids: Vec<i64> = (0..4096).collect();
        let amounts: Vec<i64> = (0..4096).map(|i| (i * 7) % 1000).collect();
        let batch = ColumnBatch::new(
            vec!["id".into(), "amount".into()],
            vec![ColumnVector::Int(ids.clone()), ColumnVector::Int(amounts.clone())],
        );

        let (cnt, sum, trace) = run_vectorized_filter_sum(&batch, 0, 3000, 1, 1095);
        let row_cnt = ids.iter().filter(|&&id| id > 3000).count();
        let row_sum: i64 = ids
            .iter()
            .zip(&amounts)
            .filter(|(&id, _)| id > 3000)
            .map(|(_, &a)| a)
            .sum();

        assert_eq!(cnt, row_cnt);
        assert_eq!(sum, row_sum);
        assert!(trace.render().contains("EXPLAIN (ANALYZE, TRACE)"));
    }
}
