use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use michi_core::{Delivery, NodeId, Tick};
use michi_traits::{Clock, Network, RealClock, RealStorage, Storage};

use crate::crypto::KeyRing;
use crate::flow::{FlowConfig, FlowController};
use crate::frame::{FrameDecoder, FrameError, MsgKind, WireFrame};

pub const WIRE_FLAG_ENCRYPTED: u16 = 0x0001;

fn frame_aad(from: NodeId, to: NodeId, seq: u64, kind: MsgKind) -> [u8; 25] {
    let mut aad = [0u8; 25];
    aad[0..8].copy_from_slice(&from.to_le_bytes());
    aad[8..16].copy_from_slice(&to.to_le_bytes());
    aad[16..24].copy_from_slice(&seq.to_le_bytes());
    aad[24] = kind as u8;
    aad
}

struct NodeEndpoint {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

pub struct TcpNetwork {
    nodes: BTreeMap<NodeId, NodeEndpoint>,
    peers: BTreeMap<NodeId, SocketAddr>,
    inbox: Arc<Mutex<Vec<Delivery>>>,
    keyring: Arc<Mutex<Option<KeyRing>>>,
    flow: BTreeMap<NodeId, FlowController>,
    partitions: Vec<(NodeId, NodeId, Tick)>,
    next_seq: u64,
    sent_frames: u64,
    encrypted_frames: u64,
    partitioned_drops: u64,
    corrupt_frames: Arc<Mutex<u64>>,
}

impl TcpNetwork {
    pub fn new() -> Self {
        Self {
            nodes: BTreeMap::new(),
            peers: BTreeMap::new(),
            inbox: Arc::new(Mutex::new(Vec::new())),
            keyring: Arc::new(Mutex::new(None)),
            flow: BTreeMap::new(),
            partitions: Vec::new(),
            next_seq: 1,
            sent_frames: 0,
            encrypted_frames: 0,
            partitioned_drops: 0,
            corrupt_frames: Arc::new(Mutex::new(0)),
        }
    }

    pub fn enable_encryption(&mut self, initial_key: [u8; 32]) {
        *self.keyring.lock().unwrap() = Some(KeyRing::new(initial_key));
    }

    pub fn rotate_key(&mut self, next_key: [u8; 32]) -> Option<u32> {
        let mut guard = self.keyring.lock().unwrap();
        guard.as_mut().map(|kr| kr.rotate(next_key))
    }

    pub fn key_rotations(&self) -> u64 {
        self.keyring
            .lock()
            .unwrap()
            .as_ref()
            .map(|kr| kr.rotations())
            .unwrap_or(0)
    }

    pub fn encrypted_frames(&self) -> u64 {
        self.encrypted_frames
    }

    pub fn addr_of(&self, node_id: NodeId) -> Option<SocketAddr> {
        self.peers.get(&node_id).copied()
    }

    pub fn bind_local(&mut self, node_id: NodeId) -> Result<SocketAddr, std::io::Error> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop);
        let inbox = Arc::clone(&self.inbox);
        let corrupt = Arc::clone(&self.corrupt_frames);
        let keyring = Arc::clone(&self.keyring);

        let handle = thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_clone.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(mut stream) = incoming {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut dec = FrameDecoder::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        match stream.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                dec.push(&buf[..n]);
                                loop {
                                    match dec.next_frame() {
                                        Ok(Some(frame)) => {
                                            if frame.kind == MsgKind::Data
                                                || frame.kind == MsgKind::Raft
                                                || frame.kind == MsgKind::Gossip
                                            {
                                                let payload = if frame.flags & WIRE_FLAG_ENCRYPTED != 0 {
                                                    let aad = frame_aad(frame.from, frame.to, frame.seq, frame.kind);
                                                    let kr_guard = keyring.lock().unwrap();
                                                    match kr_guard.as_ref().and_then(|kr| kr.open(&aad, &frame.payload).ok()) {
                                                        Some(plain) => plain,
                                                        None => {
                                                            let mut c = corrupt.lock().unwrap();
                                                            *c += 1;
                                                            continue;
                                                        }
                                                    }
                                                } else {
                                                    frame.payload
                                                };
                                                let ack = WireFrame {
                                                    kind: MsgKind::Ack,
                                                    flags: 0,
                                                    seq: frame.seq,
                                                    from: frame.to,
                                                    to: frame.from,
                                                    payload: 1u32.to_le_bytes().to_vec(),
                                                };
                                                let _ = stream.write_all(&ack.encode());
                                                let mut guard = inbox.lock().unwrap();
                                                guard.push(Delivery {
                                                    from: frame.from,
                                                    to: frame.to,
                                                    at: frame.seq,
                                                    payload,
                                                });
                                            }
                                        }
                                        Ok(None) => break,
                                        Err(_) => {
                                            let mut c = corrupt.lock().unwrap();
                                            *c += 1;
                                            break;
                                        }
                                    }
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });

        self.peers.insert(node_id, addr);
        self.flow
            .insert(node_id, FlowController::new(FlowConfig::default()));
        self.nodes.insert(
            node_id,
            NodeEndpoint {
                addr,
                stop,
                handle: Some(handle),
            },
        );
        Ok(addr)
    }

    pub fn register_peer(&mut self, node_id: NodeId, addr: SocketAddr) {
        self.peers.insert(node_id, addr);
        self.flow
            .entry(node_id)
            .or_insert_with(|| FlowController::new(FlowConfig::default()));
    }

    pub fn send_framed(&mut self, from: NodeId, to: NodeId, kind: MsgKind, payload: Vec<u8>, at: Tick) -> bool {
        if self.blocked(from, to, at) {
            self.partitioned_drops += 1;
            return false;
        }
        let addr = match self.peers.get(&to) {
            Some(&a) => a,
            None => return false,
        };
        let seq = self.next_seq;
        self.next_seq += 1;

        let (wire_flags, wire_payload) = {
            let mut kr_guard = self.keyring.lock().unwrap();
            match kr_guard.as_mut() {
                Some(kr) => {
                    let aad = frame_aad(from, to, seq, kind);
                    let sealed = kr.seal(&aad, &payload);
                    self.encrypted_frames += 1;
                    (WIRE_FLAG_ENCRYPTED, sealed)
                }
                None => (0, payload),
            }
        };

        let fc = self
            .flow
            .entry(to)
            .or_insert_with(|| FlowController::new(FlowConfig::default()));
        if fc.on_send(seq, wire_payload.len()).is_err() {
            return false;
        }

        let frame = WireFrame {
            kind,
            flags: wire_flags,
            seq,
            from,
            to,
            payload: wire_payload,
        };
        let encoded = frame.encode();

        let mut stream = match TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
            Ok(s) => s,
            Err(_) => return false,
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        if stream.write_all(&encoded).is_err() {
            return false;
        }
        let _ = stream.flush();

        let mut ack_buf = [0u8; 128];
        if let Ok(n) = stream.read(&mut ack_buf) {
            if let Ok((ack, _)) = WireFrame::decode(&ack_buf[..n]) {
                if ack.kind == MsgKind::Ack {
                    fc.on_ack(ack.seq);
                    fc.on_credit(1);
                }
            }
        }
        self.sent_frames += 1;
        true
    }

    pub fn recv_wait(&mut self, expected: usize, timeout_ms: u64) -> Vec<Delivery> {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            {
                let mut guard = self.inbox.lock().unwrap();
                if guard.len() >= expected || Instant::now() >= deadline {
                    return std::mem::take(&mut *guard);
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn sent_frames(&self) -> u64 {
        self.sent_frames
    }

    pub fn partitioned_drops(&self) -> u64 {
        self.partitioned_drops
    }

    pub fn corrupt_frames(&self) -> u64 {
        *self.corrupt_frames.lock().unwrap()
    }
}

impl Default for TcpNetwork {
    fn default() -> Self {
        Self::new()
    }
}

impl Network for TcpNetwork {
    fn send(&mut self, d: Delivery) {
        let _ = self.send_framed(d.from, d.to, MsgKind::Data, d.payload, d.at);
    }

    fn recv(&mut self, _at: Tick) -> Vec<Delivery> {
        let mut guard = self.inbox.lock().unwrap();
        std::mem::take(&mut *guard)
    }

    fn partition(&mut self, a: NodeId, b: NodeId, until: Tick) {
        self.partitions
            .retain(|&(x, y, _)| !((x == a && y == b) || (x == b && y == a)));
        self.partitions.push((a, b, until));
    }

    fn heal(&mut self, a: NodeId, b: NodeId) {
        self.partitions
            .retain(|&(x, y, _)| !((x == a && y == b) || (x == b && y == a)));
    }

    fn blocked(&self, a: NodeId, b: NodeId, at: Tick) -> bool {
        self.partitions.iter().any(|&(x, y, until)| {
            at < until && ((x == a && y == b) || (x == b && y == a))
        })
    }
}

impl Drop for TcpNetwork {
    fn drop(&mut self) {
        for (_, endpoint) in self.nodes.iter_mut() {
            endpoint.stop.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(endpoint.addr);
            if let Some(handle) = endpoint.handle.take() {
                let _ = handle.join();
            }
        }
    }
}

pub struct NetSelftestReport {
    pub nodes: usize,
    pub frames_sent: u64,
    pub tcp_delivered: usize,
    pub partitioned_drops: u64,
    pub backpressure_hits: u64,
    pub corrupt_rejected: usize,
    pub real_clock_ok: bool,
    pub real_storage_ok: bool,
}

impl NetSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.frames_sent == 6
            && self.tcp_delivered == 6
            && self.partitioned_drops == 2
            && self.backpressure_hits >= 2
            && self.corrupt_rejected == 2
            && self.real_clock_ok
            && self.real_storage_ok
    }

    pub fn render(&self) -> String {
        format!(
            "nodes={} frames_sent={} tcp_delivered={} partitioned_drops={} backpressure_hits={} corrupt_rejected={} real_clock_ok={} real_storage_ok={}\n",
            self.nodes,
            self.frames_sent,
            self.tcp_delivered,
            self.partitioned_drops,
            self.backpressure_hits,
            self.corrupt_rejected,
            self.real_clock_ok,
            self.real_storage_ok
        )
    }
}

pub fn selftest_net() -> Result<NetSelftestReport, std::io::Error> {
    let mut corrupt_rejected = 0usize;
    let sample = WireFrame {
        kind: MsgKind::Data,
        flags: 0,
        seq: 1,
        from: 1,
        to: 2,
        payload: b"michi-wire-test".to_vec(),
    };
    let mut hflip = sample.encode();
    hflip[12] ^= 0x01;
    if WireFrame::decode(&hflip) == Err(FrameError::HeaderChecksumMismatch) {
        corrupt_rejected += 1;
    }
    let mut pflip = sample.encode();
    pflip[42] ^= 0x10;
    if WireFrame::decode(&pflip) == Err(FrameError::PayloadChecksumMismatch) {
        corrupt_rejected += 1;
    }

    let mut fc = FlowController::new(FlowConfig {
        max_inflight_msgs: 2,
        max_inflight_bytes: 64,
        initial_credits: 2,
    });
    let _ = fc.on_send(1, 32);
    let _ = fc.on_send(2, 32);
    let _ = fc.on_send(3, 16);
    fc.on_credit(1);
    let _ = fc.on_send(3, 16);
    let backpressure_hits = fc.stats().backpressure_hits;

    let mut net = TcpNetwork::new();
    net.bind_local(1)?;
    net.bind_local(2)?;
    net.bind_local(3)?;

    net.send(Delivery {
        from: 1,
        to: 2,
        at: 1,
        payload: b"msg-1-2".to_vec(),
    });
    net.send(Delivery {
        from: 2,
        to: 3,
        at: 2,
        payload: b"msg-2-3".to_vec(),
    });
    net.send(Delivery {
        from: 3,
        to: 1,
        at: 3,
        payload: b"msg-3-1".to_vec(),
    });

    net.partition(1, 2, 100);
    net.send(Delivery {
        from: 1,
        to: 2,
        at: 10,
        payload: b"blocked-a".to_vec(),
    });
    net.send(Delivery {
        from: 2,
        to: 1,
        at: 20,
        payload: b"blocked-b".to_vec(),
    });
    net.heal(1, 2);

    net.send(Delivery {
        from: 1,
        to: 2,
        at: 25,
        payload: b"after-heal-1".to_vec(),
    });
    net.send(Delivery {
        from: 2,
        to: 1,
        at: 26,
        payload: b"after-heal-2".to_vec(),
    });
    net.send(Delivery {
        from: 3,
        to: 2,
        at: 27,
        payload: b"after-heal-3".to_vec(),
    });

    let delivered = net.recv_wait(6, 1000);
    let frames_sent = net.sent_frames();
    let partitioned_drops = net.partitioned_drops();
    let tcp_delivered = delivered.len();

    let mut clock = RealClock::new();
    let t0 = clock.now();
    clock.advance(10);
    let real_clock_ok = clock.now() >= t0 + 10;

    let mut dir = std::env::temp_dir();
    dir.push(format!("michi-net-real-storage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut storage = RealStorage::open(&dir)?;
    let real_storage_ok = storage.write(b"node", b"online")
        && storage.fsync()
        && storage.read(b"node") == Some(b"online".to_vec());
    let _ = std::fs::remove_dir_all(&dir);

    Ok(NetSelftestReport {
        nodes: 3,
        frames_sent,
        tcp_delivered,
        partitioned_drops,
        backpressure_hits,
        corrupt_rejected,
        real_clock_ok,
        real_storage_ok,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_tcp_network_delivers_partitions_and_heals() {
        let report = selftest_net().unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
