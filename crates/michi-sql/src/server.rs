use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use michi_txn::{IsolationLevel, TxnManager};

use crate::exec::{ExecOutput, Session};
use crate::pgwire::PgQueryResult;

const PG_PROTO_V3: u32 = 196_608;
const PG_SSL_REQUEST: u32 = 80_877_103;

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub pg_addr: String,
    pub http_addr: String,
    pub db_path: Option<String>,
    pub password: Option<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            pg_addr: "127.0.0.1:5432".to_string(),
            http_addr: "127.0.0.1:9090".to_string(),
            db_path: None,
            password: None,
        }
    }
}

#[derive(Default)]
pub struct ServerMetrics {
    pub connections_total: AtomicU64,
    pub active_connections: AtomicU64,
    pub auth_failures_total: AtomicU64,
    pub queries_total: AtomicU64,
    pub errors_total: AtomicU64,
}

pub struct ServerHandle {
    pg_addr: SocketAddr,
    http_addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    metrics: Arc<ServerMetrics>,
    pg_thread: Option<JoinHandle<()>>,
    http_thread: Option<JoinHandle<()>>,
}

impl ServerHandle {
    pub fn pg_addr(&self) -> SocketAddr {
        self.pg_addr
    }

    pub fn http_addr(&self) -> SocketAddr {
        self.http_addr
    }

    pub fn metrics(&self) -> &ServerMetrics {
        &self.metrics
    }

    pub fn shutdown(mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(t) = self.pg_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.http_thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(t) = self.pg_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.http_thread.take() {
            let _ = t.join();
        }
    }
}

pub fn start_server(config: ServerConfig) -> Result<ServerHandle, String> {
    let mgr = match &config.db_path {
        Some(path) => TxnManager::open_with_isolation(path.as_bytes(), IsolationLevel::Serializable)
            .map_err(|e| format!("failed to open wal {:?}: {:?}", path, e))?,
        None => TxnManager::in_memory_with_isolation(IsolationLevel::Serializable),
    };

    let pg_listener = TcpListener::bind(&config.pg_addr)
        .map_err(|e| format!("failed to bind pg listener {}: {}", config.pg_addr, e))?;
    let pg_addr = pg_listener
        .local_addr()
        .map_err(|e| format!("pg local_addr error: {}", e))?;
    pg_listener
        .set_nonblocking(true)
        .map_err(|e| format!("pg set_nonblocking error: {}", e))?;

    let http_listener = TcpListener::bind(&config.http_addr)
        .map_err(|e| format!("failed to bind http listener {}: {}", config.http_addr, e))?;
    let http_addr = http_listener
        .local_addr()
        .map_err(|e| format!("http local_addr error: {}", e))?;
    http_listener
        .set_nonblocking(true)
        .map_err(|e| format!("http set_nonblocking error: {}", e))?;

    let shutdown = Arc::new(AtomicBool::new(false));
    let metrics = Arc::new(ServerMetrics::default());

    let pg_shutdown = Arc::clone(&shutdown);
    let pg_metrics = Arc::clone(&metrics);
    let pg_mgr = mgr.clone();
    let pg_password = config.password.clone();
    let pg_thread = thread::spawn(move || {
        let mut workers: Vec<JoinHandle<()>> = Vec::new();
        while !pg_shutdown.load(Ordering::Relaxed) {
            match pg_listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let m = Arc::clone(&pg_metrics);
                    let s = Arc::clone(&pg_shutdown);
                    let tm = pg_mgr.clone();
                    let pw = pg_password.clone();
                    workers.push(thread::spawn(move || {
                        handle_pg_client(stream, tm, pw, m, s);
                    }));
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
        for w in workers {
            let _ = w.join();
        }
    });

    let http_shutdown = Arc::clone(&shutdown);
    let http_metrics = Arc::clone(&metrics);
    let http_mgr = mgr;
    let http_thread = thread::spawn(move || {
        while !http_shutdown.load(Ordering::Relaxed) {
            match http_listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    handle_http_client(stream, &http_mgr, &http_metrics);
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    Ok(ServerHandle {
        pg_addr,
        http_addr,
        shutdown,
        metrics,
        pg_thread: Some(pg_thread),
        http_thread: Some(http_thread),
    })
}

fn write_msg(stream: &mut TcpStream, tag: u8, body: &[u8]) -> std::io::Result<()> {
    let len = (body.len() + 4) as u32;
    stream.write_all(&[tag])?;
    stream.write_all(&len.to_be_bytes())?;
    stream.write_all(body)?;
    Ok(())
}

fn read_u32_be(stream: &mut TcpStream) -> std::io::Result<u32> {
    let mut b = [0u8; 4];
    stream.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}

fn read_tagged_msg(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut tag = [0u8; 1];
    stream.read_exact(&mut tag)?;
    let len = read_u32_be(stream)? as usize;
    if len < 4 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid message len",
        ));
    }
    let mut body = vec![0u8; len - 4];
    stream.read_exact(&mut body)?;
    Ok((tag[0], body))
}

fn send_row_description(stream: &mut TcpStream, headers: &[&str]) -> std::io::Result<()> {
    let mut body = Vec::new();
    body.extend_from_slice(&(headers.len() as u16).to_be_bytes());
    for h in headers {
        body.extend_from_slice(h.as_bytes());
        body.push(0);
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&0u16.to_be_bytes());
        body.extend_from_slice(&25u32.to_be_bytes());
        body.extend_from_slice(&(-1i16).to_be_bytes());
        body.extend_from_slice(&(-1i32).to_be_bytes());
        body.extend_from_slice(&0u16.to_be_bytes());
    }
    write_msg(stream, b'T', &body)
}

fn send_data_row(stream: &mut TcpStream, cells: &[Option<&str>]) -> std::io::Result<()> {
    let mut body = Vec::new();
    body.extend_from_slice(&(cells.len() as u16).to_be_bytes());
    for cell in cells {
        match cell {
            None => body.extend_from_slice(&(-1i32).to_be_bytes()),
            Some(s) => {
                body.extend_from_slice(&(s.len() as i32).to_be_bytes());
                body.extend_from_slice(s.as_bytes());
            }
        }
    }
    write_msg(stream, b'D', &body)
}

fn send_error(stream: &mut TcpStream, msg: &str) -> std::io::Result<()> {
    let mut body = Vec::new();
    body.push(b'S');
    body.extend_from_slice(b"ERROR\0");
    body.push(b'M');
    body.extend_from_slice(msg.as_bytes());
    body.push(0);
    body.push(0);
    write_msg(stream, b'E', &body)
}

fn send_param_status(stream: &mut TcpStream, name: &str, value: &str) -> std::io::Result<()> {
    let mut body = Vec::new();
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    body.extend_from_slice(value.as_bytes());
    body.push(0);
    write_msg(stream, b'S', &body)
}

fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn handle_pg_client(
    mut stream: TcpStream,
    mgr: TxnManager,
    password: Option<String>,
    metrics: Arc<ServerMetrics>,
    shutdown: Arc<AtomicBool>,
) {
    metrics.connections_total.fetch_add(1, Ordering::Relaxed);
    metrics.active_connections.fetch_add(1, Ordering::Relaxed);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));

    let mut session = Session::from_manager(mgr);
    let _ = run_pg_session(&mut stream, &mut session, password.as_deref(), &metrics, &shutdown);

    if session.in_txn() {
        let _ = session.execute("ROLLBACK;");
    }
    metrics.active_connections.fetch_sub(1, Ordering::Relaxed);
}

fn run_pg_session(
    stream: &mut TcpStream,
    session: &mut Session,
    password: Option<&str>,
    metrics: &ServerMetrics,
    shutdown: &AtomicBool,
) -> std::io::Result<()> {
    loop {
        let startup_len = read_u32_be(stream)? as usize;
        if startup_len < 8 || startup_len > 65_536 {
            return Ok(());
        }
        let mut rest = vec![0u8; startup_len - 4];
        stream.read_exact(&mut rest)?;
        let code = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
        if code == PG_SSL_REQUEST {
            stream.write_all(b"N")?;
            stream.flush()?;
            continue;
        }
        if code != PG_PROTO_V3 {
            send_error(stream, "unsupported protocol version")?;
            return Ok(());
        }
        break;
    }

    if let Some(expected_pw) = password {
        write_msg(stream, b'R', &3u32.to_be_bytes())?;
        stream.flush()?;
        let (tag, body) = read_tagged_msg(stream)?;
        let provided = match body.iter().position(|&b| b == 0) {
            Some(end) => &body[..end],
            None => &body,
        };
        if tag != b'p' || !ct_eq_bytes(provided, expected_pw.as_bytes()) {
            metrics.auth_failures_total.fetch_add(1, Ordering::Relaxed);
            send_error(stream, "password authentication failed")?;
            stream.flush()?;
            return Ok(());
        }
    }

    write_msg(stream, b'R', &0u32.to_be_bytes())?;
    send_param_status(stream, "server_version", "15.0 (MichiDB)")?;
    send_param_status(stream, "client_encoding", "UTF8")?;
    write_msg(stream, b'Z', &[b'I'])?;
    stream.flush()?;

    while !shutdown.load(Ordering::Relaxed) {
        let (tag, body) = match read_tagged_msg(stream) {
            Ok(pair) => pair,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        };
        match tag {
            b'X' => break,
            b'Q' => {
                metrics.queries_total.fetch_add(1, Ordering::Relaxed);
                let sql_bytes = match body.iter().position(|&b| b == 0) {
                    Some(end) => &body[..end],
                    None => &body,
                };
                let sql = String::from_utf8_lossy(sql_bytes).into_owned();
                match session.execute(&sql) {
                    Ok(outputs) => {
                        for out in outputs {
                            match out {
                                ExecOutput::Ok(msg) => {
                                    let mut cbody = msg.into_bytes();
                                    cbody.push(0);
                                    write_msg(stream, b'C', &cbody)?;
                                }
                                ExecOutput::Value(opt) => {
                                    send_row_description(stream, &["value"])?;
                                    send_data_row(stream, &[opt.as_deref()])?;
                                    let mut cbody = b"SELECT 1".to_vec();
                                    cbody.push(0);
                                    write_msg(stream, b'C', &cbody)?;
                                }
                                ExecOutput::Rows { headers, rows } => {
                                    send_row_description(stream, &headers)?;
                                    for r in &rows {
                                        let cells: Vec<Option<&str>> =
                                            r.iter().map(|s| Some(s.as_str())).collect();
                                        send_data_row(stream, &cells)?;
                                    }
                                    let mut cbody = format!("SELECT {}", rows.len()).into_bytes();
                                    cbody.push(0);
                                    write_msg(stream, b'C', &cbody)?;
                                }
                                ExecOutput::Explain(plan) => {
                                    send_row_description(stream, &["QUERY PLAN"])?;
                                    for line in plan.lines() {
                                        send_data_row(stream, &[Some(line)])?;
                                    }
                                    let mut cbody = b"EXPLAIN".to_vec();
                                    cbody.push(0);
                                    write_msg(stream, b'C', &cbody)?;
                                }
                            }
                        }
                    }
                    Err(err) => {
                        metrics.errors_total.fetch_add(1, Ordering::Relaxed);
                        send_error(stream, &err.render(&sql))?;
                    }
                }
                let tx_status = if session.in_txn() { b'T' } else { b'I' };
                write_msg(stream, b'Z', &[tx_status])?;
                stream.flush()?;
            }
            _ => {
                metrics.errors_total.fetch_add(1, Ordering::Relaxed);
                send_error(stream, "unsupported message tag")?;
                let tx_status = if session.in_txn() { b'T' } else { b'I' };
                write_msg(stream, b'Z', &[tx_status])?;
                stream.flush()?;
            }
        }
    }
    Ok(())
}

fn handle_http_client(mut stream: TcpStream, mgr: &TxnManager, metrics: &ServerMetrics) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let mut buf = [0u8; 2048];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let first_line = req.lines().next().unwrap_or("");
    let path = first_line.split_whitespace().nth(1).unwrap_or("/");

    let tstats = mgr.stats();
    let (status, content_type, body) = match path {
        "/health" => {
            let body = format!(
                "{{\"status\":\"ok\",\"engine\":\"michi-db\",\"isolation\":\"SSI\",\"committed\":{},\"active_connections\":{}}}\n",
                tstats.committed,
                metrics.active_connections.load(Ordering::Relaxed)
            );
            ("200 OK", "application/json", body)
        }
        "/metrics" => {
            let body = format!(
                "# TYPE michi_connections_total counter\n\
michi_connections_total {}\n\
# TYPE michi_active_connections gauge\n\
michi_active_connections {}\n\
# TYPE michi_auth_failures_total counter\n\
michi_auth_failures_total {}\n\
# TYPE michi_queries_total counter\n\
michi_queries_total {}\n\
# TYPE michi_errors_total counter\n\
michi_errors_total {}\n\
# TYPE michi_txns_committed_total counter\n\
michi_txns_committed_total {}\n\
# TYPE michi_txns_aborted_total counter\n\
michi_txns_aborted_total {}\n\
# TYPE michi_mvcc_versions gauge\n\
michi_mvcc_versions {}\n",
                metrics.connections_total.load(Ordering::Relaxed),
                metrics.active_connections.load(Ordering::Relaxed),
                metrics.auth_failures_total.load(Ordering::Relaxed),
                metrics.queries_total.load(Ordering::Relaxed),
                metrics.errors_total.load(Ordering::Relaxed),
                tstats.committed,
                tstats.aborted,
                mgr.version_count()
            );
            ("200 OK", "text/plain; version=0.0.4", body)
        }
        _ => ("404 Not Found", "text/plain", "not found\n".to_string()),
    };

    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        content_type,
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

pub struct PgAuthClient {
    stream: TcpStream,
}

impl PgAuthClient {
    pub fn connect(addr: SocketAddr, user: &str, password: Option<&str>) -> Result<Self, String> {
        let mut stream = TcpStream::connect(addr).map_err(|e| e.to_string())?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));

        let mut startup = Vec::new();
        startup.extend_from_slice(&PG_PROTO_V3.to_be_bytes());
        startup.extend_from_slice(b"user\0");
        startup.extend_from_slice(user.as_bytes());
        startup.push(0);
        startup.extend_from_slice(b"database\0michi\0\0");
        let len = (startup.len() + 4) as u32;
        stream
            .write_all(&len.to_be_bytes())
            .map_err(|e| e.to_string())?;
        stream.write_all(&startup).map_err(|e| e.to_string())?;
        stream.flush().map_err(|e| e.to_string())?;

        loop {
            let (tag, body) = read_tagged_msg(&mut stream).map_err(|e| e.to_string())?;
            match tag {
                b'R' => {
                    if body.len() >= 4 {
                        let code = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                        if code == 3 {
                            let pw = password.unwrap_or("");
                            let mut pbody = pw.as_bytes().to_vec();
                            pbody.push(0);
                            write_msg(&mut stream, b'p', &pbody).map_err(|e| e.to_string())?;
                            stream.flush().map_err(|e| e.to_string())?;
                        }
                    }
                }
                b'S' => {}
                b'Z' => return Ok(Self { stream }),
                b'E' => {
                    return Err(String::from_utf8_lossy(&body).into_owned());
                }
                _ => {}
            }
        }
    }

    pub fn query(&mut self, sql: &str) -> Result<PgQueryResult, String> {
        let mut qbody = sql.as_bytes().to_vec();
        qbody.push(0);
        write_msg(&mut self.stream, b'Q', &qbody).map_err(|e| e.to_string())?;
        self.stream.flush().map_err(|e| e.to_string())?;

        let mut columns = Vec::new();
        let mut rows = Vec::new();
        let mut command_tag = String::new();
        let mut err_msg: Option<String> = None;

        loop {
            let (tag, body) = read_tagged_msg(&mut self.stream).map_err(|e| e.to_string())?;
            match tag {
                b'T' => {
                    columns.clear();
                    if body.len() >= 2 {
                        let count = u16::from_be_bytes([body[0], body[1]]) as usize;
                        let mut pos = 2usize;
                        for _ in 0..count {
                            let end = body[pos..]
                                .iter()
                                .position(|&b| b == 0)
                                .map(|i| pos + i)
                                .unwrap_or(body.len());
                            columns.push(String::from_utf8_lossy(&body[pos..end]).into_owned());
                            pos = (end + 1 + 18).min(body.len());
                        }
                    }
                }
                b'D' => {
                    if body.len() >= 2 {
                        let count = u16::from_be_bytes([body[0], body[1]]) as usize;
                        let mut pos = 2usize;
                        let mut row = Vec::with_capacity(count);
                        for _ in 0..count {
                            if pos + 4 > body.len() {
                                break;
                            }
                            let flen = i32::from_be_bytes([
                                body[pos],
                                body[pos + 1],
                                body[pos + 2],
                                body[pos + 3],
                            ]);
                            pos += 4;
                            if flen < 0 {
                                row.push(None);
                            } else {
                                let end = (pos + flen as usize).min(body.len());
                                row.push(Some(
                                    String::from_utf8_lossy(&body[pos..end]).into_owned(),
                                ));
                                pos = end;
                            }
                        }
                        rows.push(row);
                    }
                }
                b'C' => {
                    let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
                    command_tag = String::from_utf8_lossy(&body[..end]).into_owned();
                }
                b'E' => {
                    err_msg = Some(String::from_utf8_lossy(&body).into_owned());
                }
                b'Z' => {
                    if let Some(e) = err_msg {
                        return Err(e);
                    }
                    return Ok(PgQueryResult {
                        columns,
                        rows,
                        command_tag,
                    });
                }
                _ => {}
            }
        }
    }

    pub fn close(mut self) {
        let _ = write_msg(&mut self.stream, b'X', &[]);
        let _ = self.stream.flush();
    }
}

pub fn http_get(addr: SocketAddr, path: &str) -> Result<String, String> {
    let mut stream = TcpStream::connect(addr).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let req = format!("GET {} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", path);
    stream
        .write_all(req.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut resp = String::new();
    stream
        .read_to_string(&mut resp)
        .map_err(|e| e.to_string())?;
    Ok(resp)
}

pub struct ServeSelftestReport {
    pub seed: u64,
    pub clients: usize,
    pub queries: u64,
    pub auth_rejected: bool,
    pub rollback_isolated: bool,
    pub persisted_after_restart: bool,
    pub health_200: bool,
    pub metrics_ok: bool,
}

impl ServeSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.clients == 4
            && self.queries >= 20
            && self.auth_rejected
            && self.rollback_isolated
            && self.persisted_after_restart
            && self.health_200
            && self.metrics_ok
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} clients={} queries={} auth_rejected={} rollback_isolated={} persisted_after_restart={} health_200={} metrics_ok={}\n",
            self.seed,
            self.clients,
            self.queries,
            self.auth_rejected,
            self.rollback_isolated,
            self.persisted_after_restart,
            self.health_200,
            self.metrics_ok
        )
    }
}

pub fn selftest_serve(seed: u64) -> Result<ServeSelftestReport, String> {
    let mut wal = std::env::temp_dir();
    wal.push(format!("michi-serve-selftest-{}-{}.wal", std::process::id(), seed));
    let _ = std::fs::remove_file(&wal);
    let wal_str = wal.to_string_lossy().into_owned();

    let cfg = ServerConfig {
        pg_addr: "127.0.0.1:0".to_string(),
        http_addr: "127.0.0.1:0".to_string(),
        db_path: Some(wal_str.clone()),
        password: Some("michi-secret".to_string()),
    };
    let srv = start_server(cfg.clone())?;
    let pg_addr = srv.pg_addr();
    let http_addr = srv.http_addr();

    let auth_rejected = PgAuthClient::connect(pg_addr, "michi", Some("wrong-pw")).is_err();

    let mut handles = Vec::new();
    for cid in 0..4usize {
        handles.push(thread::spawn(move || -> Result<(), String> {
            let mut client = PgAuthClient::connect(pg_addr, "michi", Some("michi-secret"))?;
            client.query("BEGIN;")?;
            for j in 0..3usize {
                let sql = format!("PUT 'c{}:k{}' 'val-{}-{}';", cid, j, cid, j);
                client.query(&sql)?;
            }
            client.query("COMMIT;")?;
            client.close();
            Ok(())
        }));
    }
    for h in handles {
        h.join().map_err(|_| "client thread panicked".to_string())??;
    }

    let mut rb_client = PgAuthClient::connect(pg_addr, "michi", Some("michi-secret"))?;
    rb_client.query("BEGIN;")?;
    rb_client.query("PUT 'rolled:back' 'never';")?;
    rb_client.query("ROLLBACK;")?;
    let rb_check = rb_client.query("GET 'rolled:back';")?;
    let rollback_isolated = rb_check
        .rows
        .first()
        .and_then(|r| r.first())
        .map(|c| c.is_none())
        .unwrap_or(false);
    rb_client.close();

    let health_resp = http_get(http_addr, "/health")?;
    let health_200 =
        health_resp.starts_with("HTTP/1.1 200 OK") && health_resp.contains("\"status\":\"ok\"");

    let metrics_resp = http_get(http_addr, "/metrics")?;
    let metrics_ok = metrics_resp.starts_with("HTTP/1.1 200 OK")
        && metrics_resp.contains("michi_queries_total ")
        && metrics_resp.contains("michi_txns_committed_total ");

    let queries = srv.metrics().queries_total.load(Ordering::Relaxed);
    srv.shutdown();

    let srv2 = start_server(cfg)?;
    let mut verify_client = PgAuthClient::connect(srv2.pg_addr(), "michi", Some("michi-secret"))?;
    let sel = verify_client.query("SELECT * FROM kv ORDER BY key ASC;")?;
    let rb_after = verify_client.query("GET 'rolled:back';")?;
    verify_client.close();
    srv2.shutdown();

    let _ = std::fs::remove_file(&wal);

    let persisted_after_restart = sel.rows.len() == 12
        && rb_after
            .rows
            .first()
            .and_then(|r| r.first())
            .map(|c| c.is_none())
            .unwrap_or(false);

    Ok(ServeSelftestReport {
        seed,
        clients: 4,
        queries,
        auth_rejected,
        rollback_isolated,
        persisted_after_restart,
        health_200,
        metrics_ok,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_server_multi_client_auth_http_and_restart_persistence() {
        let report = selftest_serve(42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
