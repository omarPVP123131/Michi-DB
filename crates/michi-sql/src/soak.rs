use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use michi_rng::Pcg32;
use michi_verify::{check_kv, Event, Op, Reply};

use crate::driver::{ConnectionPool, PreparedStatement};
use crate::server::{http_get, start_server, PgAuthClient, ServerConfig};

pub struct SoakReport {
    pub seed: u64,
    pub rounds: usize,
    pub workers: usize,
    pub committed_txns: usize,
    pub rolled_back_txns: usize,
    pub health_checks: usize,
    pub lost: usize,
    pub corrupted: usize,
    pub rollback_leaks: usize,
    pub linearizable: bool,
}

impl SoakReport {
    pub fn is_ok(&self) -> bool {
        self.rounds > 0
            && self.workers > 0
            && self.committed_txns >= self.rounds * self.workers
            && self.rolled_back_txns == self.rounds
            && self.health_checks == self.rounds
            && self.lost == 0
            && self.corrupted == 0
            && self.rollback_leaks == 0
            && self.linearizable
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} rounds={} workers={} committed_txns={} rolled_back={} health_checks={} lost={} corrupted={} rollback_leaks={} linearizable={}\n",
            self.seed,
            self.rounds,
            self.workers,
            self.committed_txns,
            self.rolled_back_txns,
            self.health_checks,
            self.lost,
            self.corrupted,
            self.rollback_leaks,
            self.linearizable
        )
    }
}

pub fn selftest_soak(seed: u64, rounds: usize, workers: usize) -> Result<SoakReport, String> {
    let rounds = rounds.max(1);
    let workers = workers.max(1);
    let mut wal = std::env::temp_dir();
    wal.push(format!(
        "michi-soak-{}-{}.wal",
        std::process::id(),
        seed
    ));
    let _ = std::fs::remove_file(&wal);
    let wal_str = wal.to_string_lossy().into_owned();

    let cfg = ServerConfig {
        pg_addr: "127.0.0.1:0".to_string(),
        http_addr: "127.0.0.1:0".to_string(),
        db_path: Some(wal_str),
        password: Some("soak-secret".to_string()),
        rbac: None,
    };

    let ledger: Arc<Mutex<BTreeMap<String, String>>> = Arc::new(Mutex::new(BTreeMap::new()));
    let history: Arc<Mutex<Vec<Event>>> = Arc::new(Mutex::new(Vec::new()));
    let next_op_id = Arc::new(AtomicU64::new(1));
    let mut committed_txns = 0usize;
    let mut rolled_back_txns = 0usize;
    let mut health_checks = 0usize;
    let mut rolled_back_keys: Vec<String> = Vec::new();

    for round in 0..rounds {
        let srv = start_server(cfg.clone())?;
        let pg_addr = srv.pg_addr();
        let http_addr = srv.http_addr();
        let pool = ConnectionPool::new(pg_addr, "soak", Some("soak-secret".to_string()), 3);

        let mut handles = Vec::with_capacity(workers);
        for w in 0..workers {
            let p = pool.clone();
            let led = Arc::clone(&ledger);
            let hist = Arc::clone(&history);
            let op_gen = Arc::clone(&next_op_id);
            handles.push(thread::spawn(move || -> Result<usize, String> {
                let mut rng = Pcg32::new(seed ^ ((round as u64) << 16) ^ (w as u64), 32);
                let put_stmt = PreparedStatement::new("PUT $1 $2;");
                let mut conn = p.acquire()?;
                conn.query("BEGIN;")?;
                let mut written = Vec::new();
                for j in 0..2usize {
                    let k = format!("soak:w{}:k{}", w, j);
                    let v = format!("r{}-v{}", round, rng.next_u32() % 100_000);
                    let sql = put_stmt.bind(&[&k, &v]).map_err(|e| e.to_string())?;
                    conn.query(&sql)?;
                    written.push((k, v));
                }
                conn.query("COMMIT;")?;
                {
                    let mut map = led.lock().unwrap();
                    let mut h = hist.lock().unwrap();
                    for (k, v) in written {
                        let id = op_gen.fetch_add(1, Ordering::SeqCst);
                        h.push(Event::invoke(
                            id,
                            Op::Put(k.as_bytes().to_vec(), v.as_bytes().to_vec()),
                        ));
                        h.push(Event::respond(id, Reply::Put));
                        map.insert(k, v);
                    }
                }
                Ok(1)
            }));
        }

        for h in handles {
            committed_txns += h.join().map_err(|_| "soak worker panicked".to_string())??;
        }

        let rb_key = format!("soak:rb:r{}", round);
        {
            let mut conn = pool.acquire()?;
            conn.query("BEGIN;")?;
            let put_stmt = PreparedStatement::new("PUT $1 $2;");
            let sql = put_stmt
                .bind(&[&rb_key, "never-committed"])
                .map_err(|e| e.to_string())?;
            conn.query(&sql)?;
            conn.query("ROLLBACK;")?;
        }
        rolled_back_keys.push(rb_key);
        rolled_back_txns += 1;

        let health = http_get(http_addr, "/health")?;
        let metrics = http_get(http_addr, "/metrics")?;
        if health.starts_with("HTTP/1.1 200 OK")
            && health.contains("\"status\":\"ok\"")
            && metrics.starts_with("HTTP/1.1 200 OK")
            && metrics.contains("michi_txns_committed_total ")
        {
            health_checks += 1;
        }

        pool.close_all();
        srv.shutdown();
    }

    let audit_srv = start_server(cfg)?;
    let mut auditor = PgAuthClient::connect(audit_srv.pg_addr(), "audit", Some("soak-secret"))?;
    let get_stmt = PreparedStatement::new("GET $1;");

    let mut lost = 0usize;
    let mut corrupted = 0usize;
    let mut rollback_leaks = 0usize;

    let expected_map = ledger.lock().unwrap().clone();
    {
        let mut h = history.lock().unwrap();
        for (k, expected_v) in &expected_map {
            let sql = get_stmt.bind(&[k]).map_err(|e| e.to_string())?;
            let res = auditor.query(&sql)?;
            let got = res
                .rows
                .first()
                .and_then(|r| r.first())
                .and_then(|c| c.clone());
            let id = next_op_id.fetch_add(1, Ordering::SeqCst);
            h.push(Event::invoke(id, Op::Get(k.as_bytes().to_vec())));
            h.push(Event::respond(
                id,
                Reply::Get(got.as_ref().map(|s| s.as_bytes().to_vec())),
            ));
            match got {
                None => lost += 1,
                Some(ref actual) if actual != expected_v => corrupted += 1,
                Some(_) => {}
            }
        }
    }

    for rb_k in &rolled_back_keys {
        let sql = get_stmt.bind(&[rb_k]).map_err(|e| e.to_string())?;
        let res = auditor.query(&sql)?;
        let got = res
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|c| c.clone());
        if got.is_some() {
            rollback_leaks += 1;
        }
    }

    auditor.close();
    audit_srv.shutdown();
    let _ = std::fs::remove_file(&wal);

    let linearizable = check_kv(&history.lock().unwrap()).is_linearizable();

    Ok(SoakReport {
        seed,
        rounds,
        workers,
        committed_txns,
        rolled_back_txns,
        health_checks,
        lost,
        corrupted,
        rollback_leaks,
        linearizable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soak_rolling_restarts_zero_loss_and_linearizable() {
        let report = selftest_soak(42, 3, 4).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
