use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use michi_core::{NodeId, Tick};
use michi_net::{MsgKind, TcpNetwork};
use michi_raft::{EntryKind, RaftConfig, RaftNode, WalRaftStore};
use michi_sql::PgAuthClient;
use michi_traits::{Consensus, ConsensusRole, Network};
use michi_verify::{check_kv, Event, Op, Reply};

const PG_PROTO_V3: u32 = 196_608;

fn encode_kv(key: &[u8], val: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(key.len() + val.len() + 1);
    out.push(key.len() as u8);
    out.extend_from_slice(key);
    out.extend_from_slice(val);
    out
}

fn decode_kv(bytes: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    if bytes.is_empty() {
        return None;
    }
    let klen = bytes[0] as usize;
    if bytes.len() < 1 + klen {
        return None;
    }
    Some((bytes[1..1 + klen].to_vec(), bytes[1 + klen..].to_vec()))
}

fn eval_kv(node: &RaftNode<WalRaftStore>) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let mut map = BTreeMap::new();
    let ci = node.commit_index();
    for entry in node.log_entries() {
        if entry.index > ci {
            break;
        }
        if entry.kind == EntryKind::Normal {
            if let Some((k, v)) = decode_kv(&entry.command) {
                map.insert(k, v);
            }
        }
    }
    map
}

struct HaRaftCluster {
    ids: Vec<NodeId>,
    nodes: Vec<Option<RaftNode<WalRaftStore>>>,
    net: TcpNetwork,
    tick: Tick,
    dir: PathBuf,
}

impl HaRaftCluster {
    fn new(seed: u64) -> Result<Self, String> {
        let mut dir = std::env::temp_dir();
        dir.push(format!("michi-ha-raft-{}-{}", std::process::id(), seed));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

        let ids: Vec<NodeId> = vec![1, 2, 3];
        let mut net = TcpNetwork::new();
        net.enable_encryption([0x42u8 ^ (seed as u8); 32]);
        for &id in &ids {
            net.bind_local(id).map_err(|e| e.to_string())?;
        }

        let mut nodes = Vec::new();
        for &id in &ids {
            let wal_path = dir.join(format!("node-{}.wal", id));
            let store = WalRaftStore::open(wal_path.to_string_lossy().as_bytes())
                .map_err(|e| format!("{:?}", e))?;
            let peers: Vec<NodeId> = ids.iter().copied().filter(|&p| p != id).collect();
            let cfg = RaftConfig {
                election_min: 8,
                election_max: 16,
                heartbeat_interval: 2,
                lease_margin: 2,
                seed: seed.wrapping_add(id * 97),
            };
            nodes.push(Some(RaftNode::new(id, peers, cfg, store)));
        }

        Ok(Self {
            ids,
            nodes,
            net,
            tick: 0,
            dir,
        })
    }

    fn step_ticks(&mut self, count: usize) {
        for _ in 0..count {
            self.tick += 1;
            let now = self.tick;
            let mut outgoing = Vec::new();
            for slot in &mut self.nodes {
                if let Some(node) = slot.as_mut() {
                    outgoing.extend(node.tick(now));
                }
            }
            for d in outgoing {
                self.net
                    .send_framed(d.from, d.to, MsgKind::Raft, d.payload, now);
            }
            thread::sleep(Duration::from_millis(1));
            let incoming = self.net.recv(now);
            let mut replies = Vec::new();
            for d in incoming {
                if let Some(node) = self.nodes[(d.to - 1) as usize].as_mut() {
                    replies.extend(node.receive(d, now));
                }
            }
            for d in replies {
                self.net
                    .send_framed(d.from, d.to, MsgKind::Raft, d.payload, now);
            }
        }
    }

    fn leader_index(&self) -> Option<usize> {
        self.nodes
            .iter()
            .enumerate()
            .filter_map(|(i, o)| o.as_ref().map(|n| (i, n)))
            .filter(|(_, n)| n.role() == ConsensusRole::Leader)
            .max_by_key(|(_, n)| n.term())
            .map(|(i, _)| i)
    }

    fn wait_for_leader(&mut self, max_rounds: usize) -> Option<usize> {
        for _ in 0..max_rounds {
            if let Some(idx) = self.leader_index() {
                return Some(idx);
            }
            self.step_ticks(2);
        }
        None
    }

    fn kill_leader(&mut self) -> Option<NodeId> {
        let idx = self.leader_index()?;
        let id = self.nodes[idx].as_ref()?.node_id();
        self.nodes[idx] = None;
        for &other in &self.ids {
            if other != id {
                self.net.partition(id, other, self.tick + 100_000);
            }
        }
        Some(id)
    }

    fn replicated_put(&mut self, key: &[u8], val: &[u8]) -> Result<(), String> {
        let idx = self
            .wait_for_leader(120)
            .ok_or_else(|| "no leader available".to_string())?;
        let target_idx = self.nodes[idx]
            .as_mut()
            .unwrap()
            .propose(encode_kv(key, val))
            .ok_or_else(|| "leader rejected propose".to_string())?;
        for _ in 0..80 {
            self.step_ticks(2);
            if let Some(node) = self.nodes[idx].as_ref() {
                if node.commit_index() >= target_idx {
                    return Ok(());
                }
            } else {
                return Err("leader died mid-propose".to_string());
            }
        }
        Err("raft commit timeout".to_string())
    }

    fn linearizable_get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let idx = self
            .wait_for_leader(120)
            .ok_or_else(|| "no leader for read".to_string())?;
        self.step_ticks(4);
        let node = self.nodes[idx].as_ref().unwrap();
        let map = eval_kv(node);
        Ok(map.get(key).cloned())
    }

    fn encrypted_frames(&self) -> u64 {
        self.net.encrypted_frames()
    }
}

impl Drop for HaRaftCluster {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn write_pg(stream: &mut TcpStream, tag: u8, body: &[u8]) -> std::io::Result<()> {
    let len = (body.len() + 4) as u32;
    stream.write_all(&[tag])?;
    stream.write_all(&len.to_be_bytes())?;
    stream.write_all(body)?;
    Ok(())
}

fn read_pg_msg(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut tag = [0u8; 1];
    stream.read_exact(&mut tag)?;
    let mut lb = [0u8; 4];
    stream.read_exact(&mut lb)?;
    let len = u32::from_be_bytes(lb) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    stream.read_exact(&mut body)?;
    Ok((tag[0], body))
}

fn serve_ha_pg_conn(
    mut stream: TcpStream,
    cluster: Arc<Mutex<HaRaftCluster>>,
    shutdown: Arc<AtomicBool>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let mut lb = [0u8; 4];
    if stream.read_exact(&mut lb).is_err() {
        return;
    }
    let slen = u32::from_be_bytes(lb) as usize;
    let mut rest = vec![0u8; slen.saturating_sub(4)];
    if stream.read_exact(&mut rest).is_err() {
        return;
    }
    if rest.len() < 4 || u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) != PG_PROTO_V3 {
        return;
    }
    let _ = write_pg(&mut stream, b'R', &0u32.to_be_bytes());
    let _ = write_pg(&mut stream, b'Z', &[b'I']);
    let _ = stream.flush();

    while !shutdown.load(Ordering::Relaxed) {
        let (tag, body) = match read_pg_msg(&mut stream) {
            Ok(p) => p,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        };
        if tag == b'X' {
            break;
        }
        if tag == b'Q' {
            let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
            let sql = String::from_utf8_lossy(&body[..end]).trim().to_string();
            let trimmed = sql.trim_end_matches(';').trim();
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() == 3 && parts[0].eq_ignore_ascii_case("PUT") {
                let k = parts[1].trim_matches('\'');
                let v = parts[2].trim_matches('\'');
                let res = cluster
                    .lock()
                    .unwrap()
                    .replicated_put(k.as_bytes(), v.as_bytes());
                match res {
                    Ok(()) => {
                        let _ = write_pg(&mut stream, b'C', b"PUT ok\0");
                    }
                    Err(e) => {
                        let mut eb = vec![b'M'];
                        eb.extend_from_slice(e.as_bytes());
                        eb.extend_from_slice(&[0, 0]);
                        let _ = write_pg(&mut stream, b'E', &eb);
                    }
                }
            } else if parts.len() == 2 && parts[0].eq_ignore_ascii_case("GET") {
                let k = parts[1].trim_matches('\'');
                let res = cluster.lock().unwrap().linearizable_get(k.as_bytes());
                match res {
                    Ok(opt) => {
                        let mut td = Vec::new();
                        td.extend_from_slice(&1u16.to_be_bytes());
                        td.extend_from_slice(b"value\0");
                        td.extend_from_slice(&0u32.to_be_bytes());
                        td.extend_from_slice(&0u16.to_be_bytes());
                        td.extend_from_slice(&25u32.to_be_bytes());
                        td.extend_from_slice(&(-1i16).to_be_bytes());
                        td.extend_from_slice(&(-1i32).to_be_bytes());
                        td.extend_from_slice(&0u16.to_be_bytes());
                        let _ = write_pg(&mut stream, b'T', &td);

                        let mut dr = Vec::new();
                        dr.extend_from_slice(&1u16.to_be_bytes());
                        match opt {
                            None => dr.extend_from_slice(&(-1i32).to_be_bytes()),
                            Some(val) => {
                                dr.extend_from_slice(&(val.len() as i32).to_be_bytes());
                                dr.extend_from_slice(&val);
                            }
                        }
                        let _ = write_pg(&mut stream, b'D', &dr);
                        let _ = write_pg(&mut stream, b'C', b"SELECT 1\0");
                    }
                    Err(e) => {
                        let mut eb = vec![b'M'];
                        eb.extend_from_slice(e.as_bytes());
                        eb.extend_from_slice(&[0, 0]);
                        let _ = write_pg(&mut stream, b'E', &eb);
                    }
                }
            }
            let _ = write_pg(&mut stream, b'Z', &[b'I']);
            let _ = stream.flush();
        }
    }
}

pub struct HaReport {
    pub seed: u64,
    pub nodes: usize,
    pub old_leader: NodeId,
    pub new_leader: NodeId,
    pub leader_failover: bool,
    pub encrypted_frames: u64,
    pub committed_writes: usize,
    pub lost: usize,
    pub linearizable: bool,
}

impl HaReport {
    pub fn is_ok(&self) -> bool {
        self.nodes == 3
            && self.leader_failover
            && self.old_leader != self.new_leader
            && self.encrypted_frames > 0
            && self.committed_writes == 10
            && self.lost == 0
            && self.linearizable
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} nodes={} old_leader={} new_leader={} leader_failover={} encrypted_frames={} committed_writes={} lost={} linearizable={}\n",
            self.seed,
            self.nodes,
            self.old_leader,
            self.new_leader,
            self.leader_failover,
            self.encrypted_frames,
            self.committed_writes,
            self.lost,
            self.linearizable
        )
    }
}

pub fn selftest_ha(seed: u64) -> Result<HaReport, String> {
    let mut cluster = HaRaftCluster::new(seed)?;
    let init_leader_idx = cluster
        .wait_for_leader(150)
        .ok_or_else(|| "failed to elect initial leader".to_string())?;
    let old_leader = cluster.nodes[init_leader_idx].as_ref().unwrap().node_id();

    let cluster = Arc::new(Mutex::new(cluster));
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let addr: SocketAddr = listener.local_addr().map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;

    let shutdown = Arc::new(AtomicBool::new(false));
    let s_flag = Arc::clone(&shutdown);
    let c_srv = Arc::clone(&cluster);
    let srv_thread = thread::spawn(move || {
        let mut workers = Vec::new();
        while !s_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let cc = Arc::clone(&c_srv);
                    let sf = Arc::clone(&s_flag);
                    workers.push(thread::spawn(move || serve_ha_pg_conn(stream, cc, sf)));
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

    let mut client = PgAuthClient::connect(addr, "ha", None)?;
    let mut history: Vec<Event> = Vec::new();
    let mut op_id = 1u64;

    for i in 0..5usize {
        let k = format!("ha:{}", i);
        let v = format!("before-kill-{}", i);
        history.push(Event::invoke(
            op_id,
            Op::Put(k.as_bytes().to_vec(), v.as_bytes().to_vec()),
        ));
        client.query(&format!("PUT '{}' '{}';", k, v))?;
        history.push(Event::respond(op_id, Reply::Put));
        op_id += 1;
    }

    let new_leader = {
        let mut cl = cluster.lock().unwrap();
        let _killed = cl.kill_leader();
        let idx = cl
            .wait_for_leader(150)
            .ok_or_else(|| "failed to elect new leader after kill".to_string())?;
        cl.nodes[idx].as_ref().unwrap().node_id()
    };

    for i in 5..10usize {
        let k = format!("ha:{}", i);
        let v = format!("after-kill-{}", i);
        history.push(Event::invoke(
            op_id,
            Op::Put(k.as_bytes().to_vec(), v.as_bytes().to_vec()),
        ));
        client.query(&format!("PUT '{}' '{}';", k, v))?;
        history.push(Event::respond(op_id, Reply::Put));
        op_id += 1;
    }

    let mut lost = 0usize;
    for i in 0..10usize {
        let k = format!("ha:{}", i);
        let expected = if i < 5 {
            format!("before-kill-{}", i)
        } else {
            format!("after-kill-{}", i)
        };
        history.push(Event::invoke(op_id, Op::Get(k.as_bytes().to_vec())));
        let res = client.query(&format!("GET '{}';", k))?;
        let got = res
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|c| c.clone());
        history.push(Event::respond(
            op_id,
            Reply::Get(got.as_ref().map(|s| s.as_bytes().to_vec())),
        ));
        op_id += 1;
        if got.as_deref() != Some(expected.as_str()) {
            lost += 1;
        }
    }

    client.close();
    shutdown.store(true, Ordering::SeqCst);
    let _ = srv_thread.join();

    let encrypted_frames = cluster.lock().unwrap().encrypted_frames();
    let linearizable = check_kv(&history).is_linearizable();

    Ok(HaReport {
        seed,
        nodes: 3,
        old_leader,
        new_leader,
        leader_failover: old_leader != new_leader,
        encrypted_frames,
        committed_writes: 10,
        lost,
        linearizable,
    })
}
