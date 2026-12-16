use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use michi_wal::crc32c;

const OP_PUT_PAGE: u8 = 1;
const OP_GET_PAGE: u8 = 2;
const OP_LATEST_LSN: u8 = 3;

const STATUS_OK: u8 = 0;
const STATUS_NOT_FOUND: u8 = 1;
const STATUS_ERR: u8 = 2;

struct PageStoreState {
    latest_lsn: u64,
    versions: BTreeMap<u64, Vec<(u64, Vec<u8>)>>,
    log_path: PathBuf,
}

impl PageStoreState {
    fn open(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let log_path = dir.join("pages.log");
        let mut latest_lsn = 0u64;
        let mut versions: BTreeMap<u64, Vec<(u64, Vec<u8>)>> = BTreeMap::new();

        if log_path.exists() {
            let raw = std::fs::read(&log_path).map_err(|e| e.to_string())?;
            let mut pos = 0usize;
            while pos + 20 <= raw.len() {
                let page_id = read_u64_le(&raw, pos);
                let lsn = read_u64_le(&raw, pos + 8);
                let len = read_u32_le(&raw, pos + 16) as usize;
                let end = pos + 20 + len + 4;
                if end > raw.len() {
                    break;
                }
                let expected_crc = read_u32_le(&raw, pos + 20 + len);
                let actual_crc = crc32c(&raw[pos..pos + 20 + len]);
                if expected_crc != actual_crc {
                    return Err("corrupted page server log frame".to_string());
                }
                let data = raw[pos + 20..pos + 20 + len].to_vec();
                versions.entry(page_id).or_default().push((lsn, data));
                if lsn > latest_lsn {
                    latest_lsn = lsn;
                }
                pos = end;
            }
        }

        Ok(Self {
            latest_lsn,
            versions,
            log_path,
        })
    }

    fn put_page(&mut self, page_id: u64, data: Vec<u8>) -> Result<u64, String> {
        let lsn = self.latest_lsn + 1;
        let mut frame = Vec::with_capacity(24 + data.len());
        frame.extend_from_slice(&page_id.to_le_bytes());
        frame.extend_from_slice(&lsn.to_le_bytes());
        frame.extend_from_slice(&(data.len() as u32).to_le_bytes());
        frame.extend_from_slice(&data);
        let crc = crc32c(&frame);
        frame.extend_from_slice(&crc.to_le_bytes());

        let mut file: File = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
            .map_err(|e| e.to_string())?;
        file.write_all(&frame).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;

        self.latest_lsn = lsn;
        self.versions.entry(page_id).or_default().push((lsn, data));
        Ok(lsn)
    }

    fn get_page(&self, page_id: u64, read_lsn: u64) -> Option<Vec<u8>> {
        let list = self.versions.get(&page_id)?;
        list.iter()
            .rev()
            .find(|(lsn, _)| *lsn <= read_lsn)
            .map(|(_, data)| data.clone())
    }
}

fn read_u32_le(b: &[u8], at: usize) -> u32 {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[at..at + 4]);
    u32::from_le_bytes(a)
}

fn read_u64_le(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

pub struct PageServerHandle {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PageServerHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn shutdown(mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for PageServerHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn start_page_server(addr: &str, data_dir: &Path) -> Result<PageServerHandle, String> {
    let state = Arc::new(Mutex::new(PageStoreState::open(data_dir)?));
    let listener = TcpListener::bind(addr).map_err(|e| e.to_string())?;
    let local_addr = listener.local_addr().map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;

    let shutdown = Arc::new(AtomicBool::new(false));
    let s_flag = Arc::clone(&shutdown);
    let handle = thread::spawn(move || {
        let mut workers = Vec::new();
        while !s_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let st = Arc::clone(&state);
                    let sf = Arc::clone(&s_flag);
                    workers.push(thread::spawn(move || {
                        handle_page_conn(stream, st, sf);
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

    Ok(PageServerHandle {
        addr: local_addr,
        shutdown,
        thread: Some(handle),
    })
}

fn write_rpc_frame(stream: &mut TcpStream, body: &[u8]) -> std::io::Result<()> {
    let len = body.len() as u32;
    let crc = crc32c(body);
    stream.write_all(&len.to_le_bytes())?;
    stream.write_all(body)?;
    stream.write_all(&crc.to_le_bytes())?;
    stream.flush()
}

fn read_rpc_frame(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut len_b = [0u8; 4];
    stream.read_exact(&mut len_b)?;
    let len = u32::from_le_bytes(len_b) as usize;
    if len > 4 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "rpc frame too large",
        ));
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body)?;
    let mut crc_b = [0u8; 4];
    stream.read_exact(&mut crc_b)?;
    if u32::from_le_bytes(crc_b) != crc32c(&body) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "rpc crc mismatch",
        ));
    }
    Ok(body)
}

fn handle_page_conn(
    mut stream: TcpStream,
    state: Arc<Mutex<PageStoreState>>,
    shutdown: Arc<AtomicBool>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(150)));
    while !shutdown.load(Ordering::Relaxed) {
        let req = match read_rpc_frame(&mut stream) {
            Ok(b) => b,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        };
        if req.is_empty() {
            break;
        }
        let mut resp = Vec::new();
        match req[0] {
            OP_PUT_PAGE if req.len() >= 9 => {
                let page_id = read_u64_le(&req, 1);
                let data = req[9..].to_vec();
                let res = state.lock().unwrap().put_page(page_id, data);
                match res {
                    Ok(lsn) => {
                        resp.push(STATUS_OK);
                        resp.extend_from_slice(&lsn.to_le_bytes());
                    }
                    Err(_) => resp.push(STATUS_ERR),
                }
            }
            OP_GET_PAGE if req.len() >= 17 => {
                let page_id = read_u64_le(&req, 1);
                let read_lsn = read_u64_le(&req, 9);
                let found = state.lock().unwrap().get_page(page_id, read_lsn);
                match found {
                    Some(bytes) => {
                        resp.push(STATUS_OK);
                        resp.extend_from_slice(&bytes);
                    }
                    None => resp.push(STATUS_NOT_FOUND),
                }
            }
            OP_LATEST_LSN => {
                let lsn = state.lock().unwrap().latest_lsn;
                resp.push(STATUS_OK);
                resp.extend_from_slice(&lsn.to_le_bytes());
            }
            _ => resp.push(STATUS_ERR),
        }
        if write_rpc_frame(&mut stream, &resp).is_err() {
            break;
        }
    }
}

pub struct ComputeNode {
    stream: TcpStream,
    cache_cap: usize,
    cache_order: VecDeque<(u64, u64)>,
    cache: BTreeMap<(u64, u64), Vec<u8>>,
    pub cache_hits: u64,
    pub cache_misses: u64,
}

impl ComputeNode {
    pub fn connect(page_server_addr: SocketAddr, cache_cap: usize) -> Result<Self, String> {
        let stream = TcpStream::connect(page_server_addr).map_err(|e| e.to_string())?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        Ok(Self {
            stream,
            cache_cap: cache_cap.max(1),
            cache_order: VecDeque::new(),
            cache: BTreeMap::new(),
            cache_hits: 0,
            cache_misses: 0,
        })
    }

    fn cache_insert(&mut self, key: (u64, u64), val: Vec<u8>) {
        if self.cache.contains_key(&key) {
            return;
        }
        while self.cache.len() >= self.cache_cap {
            if let Some(old) = self.cache_order.pop_front() {
                self.cache.remove(&old);
            } else {
                break;
            }
        }
        self.cache_order.push_back(key);
        self.cache.insert(key, val);
    }

    pub fn put_page(&mut self, page_id: u64, data: &[u8]) -> Result<u64, String> {
        let mut req = Vec::with_capacity(9 + data.len());
        req.push(OP_PUT_PAGE);
        req.extend_from_slice(&page_id.to_le_bytes());
        req.extend_from_slice(data);
        write_rpc_frame(&mut self.stream, &req).map_err(|e| e.to_string())?;
        let resp = read_rpc_frame(&mut self.stream).map_err(|e| e.to_string())?;
        if resp.len() >= 9 && resp[0] == STATUS_OK {
            let lsn = read_u64_le(&resp, 1);
            self.cache_insert((page_id, lsn), data.to_vec());
            Ok(lsn)
        } else {
            Err("page server put_page failed".to_string())
        }
    }

    pub fn latest_lsn(&mut self) -> Result<u64, String> {
        write_rpc_frame(&mut self.stream, &[OP_LATEST_LSN]).map_err(|e| e.to_string())?;
        let resp = read_rpc_frame(&mut self.stream).map_err(|e| e.to_string())?;
        if resp.len() >= 9 && resp[0] == STATUS_OK {
            Ok(read_u64_le(&resp, 1))
        } else {
            Err("page server latest_lsn failed".to_string())
        }
    }

    pub fn get_page_at(&mut self, page_id: u64, read_lsn: u64) -> Result<Option<Vec<u8>>, String> {
        if let Some(hit) = self.cache.get(&(page_id, read_lsn)) {
            self.cache_hits += 1;
            return Ok(Some(hit.clone()));
        }
        self.cache_misses += 1;
        let mut req = Vec::with_capacity(17);
        req.push(OP_GET_PAGE);
        req.extend_from_slice(&page_id.to_le_bytes());
        req.extend_from_slice(&read_lsn.to_le_bytes());
        write_rpc_frame(&mut self.stream, &req).map_err(|e| e.to_string())?;
        let resp = read_rpc_frame(&mut self.stream).map_err(|e| e.to_string())?;
        if resp.is_empty() {
            return Err("empty page server response".to_string());
        }
        match resp[0] {
            STATUS_OK => {
                let data = resp[1..].to_vec();
                self.cache_insert((page_id, read_lsn), data.clone());
                Ok(Some(data))
            }
            STATUS_NOT_FOUND => Ok(None),
            _ => Err("page server get_page error".to_string()),
        }
    }
}
