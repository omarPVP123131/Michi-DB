use std::collections::VecDeque;
use std::net::SocketAddr;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use crate::disagg::{start_page_server, ComputeNode};
use crate::pgwire::PgQueryResult;
use crate::server::{start_server, PgAuthClient, ServerConfig};

#[derive(Clone, Debug)]
pub struct PreparedStatement {
    template: String,
}

impl PreparedStatement {
    pub fn new(template: &str) -> Self {
        Self {
            template: template.to_string(),
        }
    }

    pub fn escape_literal(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len() + 2);
        out.push('\'');
        for ch in raw.chars() {
            if ch == '\'' {
                out.push('\'');
                out.push('\'');
            } else if ch != '\0' {
                out.push(ch);
            }
        }
        out.push('\'');
        out
    }

    pub fn bind(&self, params: &[&str]) -> Result<String, &'static str> {
        let bytes = self.template.as_bytes();
        let mut out = String::with_capacity(self.template.len() + params.len() * 16);
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                let num_str = &self.template[i + 1..j];
                let idx: usize = num_str.parse().map_err(|_| "invalid placeholder index")?;
                if idx == 0 || idx > params.len() {
                    return Err("placeholder index out of range");
                }
                out.push_str(&Self::escape_literal(params[idx - 1]));
                i = j;
            } else {
                let ch = self.template[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        Ok(out)
    }
}

struct PoolState {
    idle: VecDeque<PgAuthClient>,
    total_open: usize,
}

struct PoolInner {
    addr: SocketAddr,
    user: String,
    password: Option<String>,
    max_size: usize,
    state: Mutex<PoolState>,
    cond: Condvar,
    hits: AtomicU64,
    misses: AtomicU64,
    created: AtomicU64,
}

#[derive(Clone)]
pub struct ConnectionPool {
    inner: Arc<PoolInner>,
}

pub struct PooledConn {
    conn: Option<PgAuthClient>,
    pool: Arc<PoolInner>,
}

impl Deref for PooledConn {
    type Target = PgAuthClient;

    fn deref(&self) -> &Self::Target {
        self.conn.as_ref().expect("pooled conn active")
    }
}

impl DerefMut for PooledConn {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.conn.as_mut().expect("pooled conn active")
    }
}

impl Drop for PooledConn {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take() {
            let mut st = self.pool.state.lock().unwrap();
            st.idle.push_back(c);
            self.pool.cond.notify_one();
        }
    }
}

impl ConnectionPool {
    pub fn new(addr: SocketAddr, user: &str, password: Option<String>, max_size: usize) -> Self {
        Self {
            inner: Arc::new(PoolInner {
                addr,
                user: user.to_string(),
                password,
                max_size: max_size.max(1),
                state: Mutex::new(PoolState {
                    idle: VecDeque::new(),
                    total_open: 0,
                }),
                cond: Condvar::new(),
                hits: AtomicU64::new(0),
                misses: AtomicU64::new(0),
                created: AtomicU64::new(0),
            }),
        }
    }

    pub fn acquire(&self) -> Result<PooledConn, String> {
        let mut st = self.inner.state.lock().unwrap();
        loop {
            if let Some(conn) = st.idle.pop_front() {
                self.inner.hits.fetch_add(1, Ordering::Relaxed);
                return Ok(PooledConn {
                    conn: Some(conn),
                    pool: Arc::clone(&self.inner),
                });
            }
            if st.total_open < self.inner.max_size {
                st.total_open += 1;
                drop(st);
                match PgAuthClient::connect(
                    self.inner.addr,
                    &self.inner.user,
                    self.inner.password.as_deref(),
                ) {
                    Ok(conn) => {
                        self.inner.misses.fetch_add(1, Ordering::Relaxed);
                        self.inner.created.fetch_add(1, Ordering::Relaxed);
                        return Ok(PooledConn {
                            conn: Some(conn),
                            pool: Arc::clone(&self.inner),
                        });
                    }
                    Err(e) => {
                        let mut st2 = self.inner.state.lock().unwrap();
                        st2.total_open = st2.total_open.saturating_sub(1);
                        self.inner.cond.notify_one();
                        return Err(e);
                    }
                }
            }
            st = self.inner.cond.wait(st).unwrap();
        }
    }

    pub fn exec_prepared(
        &self,
        stmt: &PreparedStatement,
        params: &[&str],
    ) -> Result<PgQueryResult, String> {
        let sql = stmt.bind(params).map_err(|e| e.to_string())?;
        let mut conn = self.acquire()?;
        conn.query(&sql)
    }

    pub fn hits(&self) -> u64 {
        self.inner.hits.load(Ordering::Relaxed)
    }

    pub fn created(&self) -> u64 {
        self.inner.created.load(Ordering::Relaxed)
    }

    pub fn close_all(&self) {
        let mut st = self.inner.state.lock().unwrap();
        while let Some(c) = st.idle.pop_front() {
            c.close();
        }
    }
}

pub struct DisaggReport {
    pub seed: u64,
    pub page_server_lsn: u64,
    pub compute_failover_ok: bool,
    pub historical_page_ok: bool,
    pub cache_hits: u64,
    pub pool_hits: u64,
    pub pool_conns_created: u64,
    pub sqli_blocked: bool,
}

impl DisaggReport {
    pub fn is_ok(&self) -> bool {
        self.page_server_lsn >= 10
            && self.compute_failover_ok
            && self.historical_page_ok
            && self.cache_hits >= 5
            && self.pool_hits >= 10
            && self.pool_conns_created <= 3
            && self.sqli_blocked
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} page_server_lsn={} compute_failover_ok={} historical_page_ok={} cache_hits={} pool_hits={} pool_conns={} sqli_blocked={}\n",
            self.seed,
            self.page_server_lsn,
            self.compute_failover_ok,
            self.historical_page_ok,
            self.cache_hits,
            self.pool_hits,
            self.pool_conns_created,
            self.sqli_blocked
        )
    }
}

pub fn selftest_disagg(seed: u64) -> Result<DisaggReport, String> {
    let mut page_dir = std::env::temp_dir();
    page_dir.push(format!("michi-pagesrv-{}-{}", std::process::id(), seed));
    let _ = std::fs::remove_dir_all(&page_dir);

    let ps = start_page_server("127.0.0.1:0", &page_dir)?;
    let ps_addr = ps.addr();

    let mut compute_a = ComputeNode::connect(ps_addr, 16)?;
    let mut lsn_v1 = 0u64;
    for p in 1..=8u64 {
        let lsn = compute_a.put_page(p, format!("page-{}-v1", p).as_bytes())?;
        if p == 1 {
            lsn_v1 = lsn;
        }
    }
    let lsn_v2 = compute_a.put_page(1, b"page-1-v2-updated")?;
    let lsn_v3 = compute_a.put_page(2, b"page-2-v2-updated")?;

    for _ in 0..6 {
        let _ = compute_a.get_page_at(1, lsn_v2)?;
    }
    let cache_hits = compute_a.cache_hits;
    drop(compute_a);

    ps.shutdown();
    let ps2 = start_page_server("127.0.0.1:0", &page_dir)?;
    let mut compute_b = ComputeNode::connect(ps2.addr(), 16)?;
    let page_server_lsn = compute_b.latest_lsn()?;
    let latest_p1 = compute_b.get_page_at(1, page_server_lsn)?;
    let latest_p2 = compute_b.get_page_at(2, page_server_lsn)?;
    let hist_p1 = compute_b.get_page_at(1, lsn_v1)?;
    drop(compute_b);
    ps2.shutdown();
    let _ = std::fs::remove_dir_all(&page_dir);

    let compute_failover_ok = page_server_lsn == lsn_v3
        && latest_p1.as_deref() == Some(&b"page-1-v2-updated"[..])
        && latest_p2.as_deref() == Some(&b"page-2-v2-updated"[..]);
    let historical_page_ok = hist_p1.as_deref() == Some(&b"page-1-v1"[..]);

    let srv = start_server(ServerConfig {
        pg_addr: "127.0.0.1:0".to_string(),
        http_addr: "127.0.0.1:0".to_string(),
        db_path: None,
        password: Some("pool-pw".to_string()),
        rbac: None,
    })?;
    let pool = ConnectionPool::new(srv.pg_addr(), "app", Some("pool-pw".to_string()), 3);

    let put_stmt = PreparedStatement::new("PUT $1 $2;");
    let get_stmt = PreparedStatement::new("GET $1;");
    pool.exec_prepared(&put_stmt, &["victim", "safe-value"])?;

    let evil = "innocent'; DELETE 'victim'; --";
    pool.exec_prepared(&put_stmt, &["note", evil])?;
    let victim_res = pool.exec_prepared(&get_stmt, &["victim"])?;
    let note_res = pool.exec_prepared(&get_stmt, &["note"])?;
    let sqli_blocked = victim_res
        .rows
        .first()
        .and_then(|r| r.first())
        .and_then(|c| c.as_deref())
        == Some("safe-value")
        && note_res
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|c| c.as_deref())
            == Some(evil);

    let mut workers = Vec::new();
    for w in 0..8usize {
        let p = pool.clone();
        let st = put_stmt.clone();
        workers.push(thread::spawn(move || -> Result<(), String> {
            for j in 0..3usize {
                let k = format!("w{}:k{}", w, j);
                let v = format!("v-{}-{}", w, j);
                p.exec_prepared(&st, &[&k, &v])?;
            }
            Ok(())
        }));
    }
    for w in workers {
        w.join().map_err(|_| "pool worker panicked".to_string())??;
    }

    let pool_hits = pool.hits();
    let pool_conns_created = pool.created();
    pool.close_all();
    srv.shutdown();

    Ok(DisaggReport {
        seed,
        page_server_lsn,
        compute_failover_ok,
        historical_page_ok,
        cache_hits,
        pool_hits,
        pool_conns_created,
        sqli_blocked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disaggregated_page_server_failover_and_pooled_prepared_driver() {
        let report = selftest_disagg(42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
