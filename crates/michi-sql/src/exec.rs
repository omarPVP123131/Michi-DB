use michi_txn::{IsolationLevel, Txn, TxnError, TxnManager};

use crate::lexer::highlight_ansi;
use crate::parser::{parse_script, CmpOp, Column, Expr, Field, ParseError, Stmt};
use crate::plan::{build_plan, Plan, TxnAction};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SqlError {
    Parse(ParseError),
    Txn(TxnError),
    NoActiveTxn,
    TxnAlreadyActive,
}

impl SqlError {
    pub fn render(&self, source: &str) -> String {
        match self {
            SqlError::Parse(err) => err.render(source),
            SqlError::Txn(err) => format!("txn error: {:?}", err),
            SqlError::NoActiveTxn => "error: no active transaction".to_string(),
            SqlError::TxnAlreadyActive => "error: transaction already active".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecOutput {
    Ok(String),
    Value(Option<String>),
    Rows {
        headers: Vec<&'static str>,
        rows: Vec<Vec<String>>,
    },
    Explain(String),
}

impl ExecOutput {
    pub fn render(&self) -> String {
        match self {
            ExecOutput::Ok(msg) => msg.clone(),
            ExecOutput::Value(Some(v)) => v.clone(),
            ExecOutput::Value(None) => "(null)".to_string(),
            ExecOutput::Explain(plan) => plan.clone(),
            ExecOutput::Rows { headers, rows } => render_table(headers, rows),
        }
    }
}

fn render_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i < widths.len() && cell.len() > widths[i] {
                widths[i] = cell.len();
            }
        }
    }

    let mut out = String::new();
    let sep: Vec<String> = widths.iter().map(|&w| "-".repeat(w + 2)).collect();
    let border = format!("+{}+\n", sep.join("+"));

    out.push_str(&border);
    out.push('|');
    for (i, h) in headers.iter().enumerate() {
        out.push_str(&format!(" {:width$} |", h, width = widths[i]));
    }
    out.push('\n');
    out.push_str(&border);

    for row in rows {
        out.push('|');
        for (i, cell) in row.iter().enumerate() {
            out.push_str(&format!(" {:width$} |", cell, width = widths[i]));
        }
        out.push('\n');
    }
    out.push_str(&border);
    out.push_str(&format!("({} rows)", rows.len()));
    out
}

fn like_match(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let mut dp = vec![vec![false; p.len() + 1]; t.len() + 1];
    dp[0][0] = true;
    for j in 1..=p.len() {
        if p[j - 1] == '%' {
            dp[0][j] = dp[0][j - 1];
        }
    }
    for i in 1..=t.len() {
        for j in 1..=p.len() {
            if p[j - 1] == '%' {
                dp[i][j] = dp[i - 1][j] || dp[i][j - 1];
            } else if p[j - 1] == '_' || p[j - 1] == t[i - 1] {
                dp[i][j] = dp[i - 1][j - 1];
            }
        }
    }
    dp[t.len()][p.len()]
}

fn eval_expr(expr: &Expr, key: &str, value: &str) -> bool {
    match expr {
        Expr::Cmp {
            field,
            op,
            value: rhs,
        } => {
            let lhs = match field {
                Field::Key => key,
                Field::Value => value,
            };
            match op {
                CmpOp::Eq => lhs == rhs,
                CmpOp::Neq => lhs != rhs,
                CmpOp::Lt => lhs < rhs.as_str(),
                CmpOp::Le => lhs <= rhs.as_str(),
                CmpOp::Gt => lhs > rhs.as_str(),
                CmpOp::Ge => lhs >= rhs.as_str(),
                CmpOp::Prefix => lhs.starts_with(rhs.as_str()),
                CmpOp::Like => like_match(lhs, rhs),
            }
        }
        Expr::And(a, b) => eval_expr(a, key, value) && eval_expr(b, key, value),
        Expr::Or(a, b) => eval_expr(a, key, value) || eval_expr(b, key, value),
        Expr::Not(inner) => !eval_expr(inner, key, value),
    }
}

fn project_rows(
    columns: &[Column],
    pairs: Vec<(String, String)>,
) -> (Vec<&'static str>, Vec<Vec<String>>) {
    let mut headers = Vec::new();
    for col in columns {
        match col {
            Column::Star => {
                headers.push("key");
                headers.push("value");
            }
            Column::Key => headers.push("key"),
            Column::Value => headers.push("value"),
        }
    }
    let mut rows = Vec::with_capacity(pairs.len());
    for (k, v) in pairs {
        let mut row = Vec::with_capacity(headers.len());
        for col in columns {
            match col {
                Column::Star => {
                    row.push(k.clone());
                    row.push(v.clone());
                }
                Column::Key => row.push(k.clone()),
                Column::Value => row.push(v.clone()),
            }
        }
        rows.push(row);
    }
    (headers, rows)
}

pub struct Session {
    mgr: TxnManager,
    active: Option<Txn>,
}

impl Session {
    pub fn in_memory() -> Self {
        Self {
            mgr: TxnManager::in_memory_with_isolation(IsolationLevel::Serializable),
            active: None,
        }
    }

    pub fn open(wal_path: &[u8]) -> Result<Self, SqlError> {
        let mgr = TxnManager::open_with_isolation(wal_path, IsolationLevel::Serializable)
            .map_err(SqlError::Txn)?;
        Ok(Self { mgr, active: None })
    }

    pub fn from_manager(mgr: TxnManager) -> Self {
        Self { mgr, active: None }
    }

    pub fn in_txn(&self) -> bool {
        self.active.is_some()
    }

    pub fn current_ts(&self) -> u64 {
        self.mgr.current_ts()
    }

    pub fn execute(&mut self, input: &str) -> Result<Vec<ExecOutput>, SqlError> {
        let stmts = parse_script(input).map_err(SqlError::Parse)?;
        let mut outputs = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            outputs.push(self.execute_stmt(&stmt)?);
        }
        Ok(outputs)
    }

    fn execute_stmt(&mut self, stmt: &Stmt) -> Result<ExecOutput, SqlError> {
        if let Stmt::Explain(inner) = stmt {
            let plan = build_plan(inner);
            return Ok(ExecOutput::Explain(plan.explain()));
        }

        let plan = build_plan(stmt);
        match plan {
            Plan::TxnControl(TxnAction::Begin) => {
                if self.active.is_some() {
                    return Err(SqlError::TxnAlreadyActive);
                }
                let txn = self.mgr.begin();
                let ts = txn.start_ts();
                self.active = Some(txn);
                Ok(ExecOutput::Ok(format!("BEGIN ok (start_ts={})", ts)))
            }
            Plan::TxnControl(TxnAction::Commit) => {
                let txn = self.active.take().ok_or(SqlError::NoActiveTxn)?;
                let ts = txn.commit().map_err(SqlError::Txn)?;
                Ok(ExecOutput::Ok(format!("COMMIT ok (commit_ts={})", ts)))
            }
            Plan::TxnControl(TxnAction::Rollback) => {
                let txn = self.active.take().ok_or(SqlError::NoActiveTxn)?;
                txn.abort();
                Ok(ExecOutput::Ok("ROLLBACK ok".to_string()))
            }
            Plan::TxnControl(TxnAction::Gc) => {
                let rep = self.mgr.gc();
                Ok(ExecOutput::Ok(format!(
                    "GC watermark={} removed={} tombstones={} remaining={}",
                    rep.watermark_ts,
                    rep.versions_removed,
                    rep.tombstones_reclaimed,
                    rep.versions_remaining
                )))
            }
            Plan::TxnControl(TxnAction::Stats) => {
                let s = self.mgr.stats();
                Ok(ExecOutput::Ok(format!(
                    "isolation=SSI committed={} aborted={} conflicts={} ssi_aborts={} versions={} active={}",
                    s.committed,
                    s.aborted,
                    s.conflicts,
                    s.ssi_aborts,
                    self.mgr.version_count(),
                    self.mgr.active_count()
                )))
            }
            Plan::PointPut { key, value } => {
                if let Some(txn) = self.active.as_mut() {
                    txn.put(key.into_bytes(), value.into_bytes())
                        .map_err(SqlError::Txn)?;
                    Ok(ExecOutput::Ok("PUT buffered".to_string()))
                } else {
                    let mut txn = self.mgr.begin();
                    txn.put(key.into_bytes(), value.into_bytes())
                        .map_err(SqlError::Txn)?;
                    let ts = txn.commit().map_err(SqlError::Txn)?;
                    Ok(ExecOutput::Ok(format!("PUT ok (ts={})", ts)))
                }
            }
            Plan::PointDelete { key } => {
                if let Some(txn) = self.active.as_mut() {
                    txn.delete(key.into_bytes()).map_err(SqlError::Txn)?;
                    Ok(ExecOutput::Ok("DELETE buffered".to_string()))
                } else {
                    let mut txn = self.mgr.begin();
                    txn.delete(key.into_bytes()).map_err(SqlError::Txn)?;
                    let ts = txn.commit().map_err(SqlError::Txn)?;
                    Ok(ExecOutput::Ok(format!("DELETE ok (ts={})", ts)))
                }
            }
            Plan::PointGet { key, as_of } => {
                let raw = match as_of {
                    Some(ts) => self.mgr.read_as_of(key.as_bytes(), ts),
                    None => {
                        if let Some(txn) = self.active.as_mut() {
                            txn.get(key.as_bytes()).map_err(SqlError::Txn)?
                        } else {
                            let mut txn = self.mgr.begin();
                            let v = txn.get(key.as_bytes()).map_err(SqlError::Txn)?;
                            txn.commit().map_err(SqlError::Txn)?;
                            v
                        }
                    }
                };
                Ok(ExecOutput::Value(
                    raw.map(|b| String::from_utf8_lossy(&b).into_owned()),
                ))
            }
            Plan::IndexPointLookup {
                key,
                residual,
                columns,
                as_of,
            } => {
                let raw = match as_of {
                    Some(ts) => self.mgr.read_as_of(key.as_bytes(), ts),
                    None => {
                        if let Some(txn) = self.active.as_mut() {
                            txn.get(key.as_bytes()).map_err(SqlError::Txn)?
                        } else {
                            let mut txn = self.mgr.begin();
                            let v = txn.get(key.as_bytes()).map_err(SqlError::Txn)?;
                            txn.commit().map_err(SqlError::Txn)?;
                            v
                        }
                    }
                };
                let mut pairs = Vec::new();
                if let Some(bytes) = raw {
                    let val = String::from_utf8_lossy(&bytes).into_owned();
                    let pass = match &residual {
                        Some(expr) => eval_expr(expr, &key, &val),
                        None => true,
                    };
                    if pass {
                        pairs.push((key, val));
                    }
                }
                let (headers, rows) = project_rows(&columns, pairs);
                Ok(ExecOutput::Rows { headers, rows })
            }
            Plan::RangeScan {
                start,
                end,
                residual,
                columns,
                as_of,
                order_desc,
                limit,
            } => {
                let raw_rows = match as_of {
                    Some(ts) => self.mgr.range_as_of(start.as_bytes(), end.as_bytes(), ts),
                    None => {
                        let all = self.read_all_current()?;
                        all.into_iter()
                            .filter(|(k, _)| {
                                k.as_slice() >= start.as_bytes() && k.as_slice() < end.as_bytes()
                            })
                            .collect()
                    }
                };
                self.finish_select(raw_rows, residual.as_ref(), &columns, order_desc, limit)
            }
            Plan::FullScan {
                filter,
                columns,
                as_of,
                order_desc,
                limit,
            } => {
                let raw_rows = match as_of {
                    Some(ts) => self.mgr.scan_as_of(ts),
                    None => self.read_all_current()?,
                };
                self.finish_select(raw_rows, filter.as_ref(), &columns, order_desc, limit)
            }
        }
    }

    fn read_all_current(&mut self) -> Result<Vec<(Vec<u8>, Vec<u8>)>, SqlError> {
        if let Some(txn) = self.active.as_mut() {
            txn.scan().map_err(SqlError::Txn)
        } else {
            let mut txn = self.mgr.begin();
            let rows = txn.scan().map_err(SqlError::Txn)?;
            txn.commit().map_err(SqlError::Txn)?;
            Ok(rows)
        }
    }

    fn finish_select(
        &self,
        raw_rows: Vec<(Vec<u8>, Vec<u8>)>,
        filter: Option<&Expr>,
        columns: &[Column],
        order_desc: bool,
        limit: Option<usize>,
    ) -> Result<ExecOutput, SqlError> {
        let mut pairs: Vec<(String, String)> = raw_rows
            .into_iter()
            .map(|(k, v)| {
                (
                    String::from_utf8_lossy(&k).into_owned(),
                    String::from_utf8_lossy(&v).into_owned(),
                )
            })
            .filter(|(k, v)| match filter {
                Some(expr) => eval_expr(expr, k, v),
                None => true,
            })
            .collect();

        if order_desc {
            pairs.reverse();
        }
        if let Some(n) = limit {
            pairs.truncate(n);
        }
        let (headers, rows) = project_rows(columns, pairs);
        Ok(ExecOutput::Rows { headers, rows })
    }
}

pub struct SqlSelftestReport {
    pub queries_run: usize,
    pub rows_after_restart: usize,
    pub explain_point_ok: bool,
    pub explain_range_ok: bool,
    pub as_of_ok: bool,
    pub rollback_ok: bool,
    pub highlight_ok: bool,
    pub diagnostic_ok: bool,
    pub sample_table: String,
    pub sample_explain: String,
    pub sample_highlighted: String,
}

impl SqlSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.explain_point_ok
            && self.explain_range_ok
            && self.as_of_ok
            && self.rollback_ok
            && self.highlight_ok
            && self.diagnostic_ok
            && self.rows_after_restart == 4
    }

    pub fn render(&self) -> String {
        format!(
            "highlighted: {}\n{}\n{}\nqueries={} rows_after_restart={} explain_point={} explain_range={} as_of={} rollback={} highlight={} diagnostic={}\n",
            self.sample_highlighted,
            self.sample_explain,
            self.sample_table,
            self.queries_run,
            self.rows_after_restart,
            self.explain_point_ok,
            self.explain_range_ok,
            self.as_of_ok,
            self.rollback_ok,
            self.highlight_ok,
            self.diagnostic_ok
        )
    }
}

pub fn selftest_sql(wal_path: &[u8]) -> Result<SqlSelftestReport, SqlError> {
    let _ = std::fs::remove_file(String::from_utf8_lossy(wal_path).as_ref());
    let mut queries = 0usize;

    let (ts_before_update, explain_point_ok, explain_range_ok, rollback_ok, sample_explain);
    {
        let mut session = Session::open(wal_path)?;
        session.execute("PUT 'user:1' 'ada'; PUT 'user:2' 'grace'; PUT 'user:3' 'linus'; PUT 'cfg:mode' 'ssi';")?;
        queries += 4;
        ts_before_update = session.current_ts();

        session.execute("BEGIN; PUT 'user:2' 'hopper'; PUT 'user:4' 'ken'; COMMIT;")?;
        queries += 4;

        session.execute("BEGIN; PUT 'ghost' 'never'; ROLLBACK;")?;
        queries += 3;
        let ghost = session.execute("GET 'ghost'")?;
        queries += 1;
        rollback_ok = ghost == vec![ExecOutput::Value(None)];

        let exp_pt = session.execute("EXPLAIN SELECT * FROM kv WHERE key = 'user:1'")?;
        let exp_rg = session.execute(
            "EXPLAIN SELECT key, value FROM kv WHERE key LIKE 'user:%' ORDER BY key DESC LIMIT 2",
        )?;
        queries += 2;

        explain_point_ok = exp_pt[0].render().contains("IndexPointLookup");
        sample_explain = exp_rg[0].render();
        explain_range_ok = sample_explain.contains("RangeScan");

        session.execute("DELETE 'user:3'")?;
        queries += 1;
    }

    let (rows_after_restart, as_of_ok, sample_table);
    {
        let mut reopened = Session::open(wal_path)?;
        let all = reopened.execute("SELECT * FROM kv ORDER BY key ASC")?;
        queries += 1;
        sample_table = all[0].render();
        rows_after_restart = match &all[0] {
            ExecOutput::Rows { rows, .. } => rows.len(),
            _ => 0,
        };

        let hist = reopened.execute(&format!(
            "GET 'user:2' AS OF {}",
            ts_before_update
        ))?;
        queries += 1;
        as_of_ok = hist == vec![ExecOutput::Value(Some("grace".to_string()))];
    }

    let sample_sql = "SELECT key, value FROM kv WHERE key LIKE 'user:%' ORDER BY key DESC LIMIT 2;";
    let sample_highlighted = highlight_ansi(sample_sql);
    let highlight_ok = sample_highlighted.contains("\x1b[1;36mSELECT\x1b[0m");

    let mut scratch = Session::in_memory();
    let bad = "SELECT badcol FROM kv";
    let diagnostic_ok = match scratch.execute(bad) {
        Err(err) => err.render(bad).contains("^^^^^^"),
        Ok(_) => false,
    };

    let _ = std::fs::remove_file(String::from_utf8_lossy(wal_path).as_ref());

    Ok(SqlSelftestReport {
        queries_run: queries,
        rows_after_restart,
        explain_point_ok,
        explain_range_ok,
        as_of_ok,
        rollback_ok,
        highlight_ok,
        diagnostic_ok,
        sample_table,
        sample_explain,
        sample_highlighted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_executes_crud_where_as_of_and_txns() {
        let mut s = Session::in_memory();
        s.execute("PUT 'a:1' '10'; PUT 'a:2' '20'; PUT 'b:1' '30';").unwrap();
        let ts1 = s.current_ts();
        s.execute("PUT 'a:1' '99'").unwrap();

        let res = s
            .execute("SELECT key, value FROM kv WHERE key LIKE 'a:%' ORDER BY key DESC LIMIT 1")
            .unwrap();
        assert_eq!(
            res[0],
            ExecOutput::Rows {
                headers: vec!["key", "value"],
                rows: vec![vec!["a:2".to_string(), "20".to_string()]],
            }
        );

        let old = s.execute(&format!("GET 'a:1' AS OF {}", ts1)).unwrap();
        assert_eq!(old[0], ExecOutput::Value(Some("10".to_string())));
    }

    #[test]
    fn selftest_sql_verifies_durable_restart_explain_and_highlight() {
        let path = format!("/tmp/michi-sql-test-{}.wal", std::process::id()).into_bytes();
        let report = selftest_sql(&path).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
