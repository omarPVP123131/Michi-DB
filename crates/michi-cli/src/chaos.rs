use std::collections::BTreeMap;
use std::path::PathBuf;

use michi_core::{NodeId, Tick};
use michi_net::{
    merkle_repair, plan_read_repair, GossipNode, Hint, HintedHandoff, MsgKind, PhiAccrualDetector,
    TcpNetwork,
};
use michi_raft::{EntryKind, RaftConfig, RaftInvariantTracker, RaftNode, WalRaftStore};
use michi_rng::Pcg32;
use michi_traits::{Consensus, ConsensusRole, Network};
use michi_verify::{check_kv, Event, History, Op, Reply};

pub struct RealChaosReport {
    pub seed: u64,
    pub nodes: usize,
    pub ticks: usize,
    pub violations: u64,
    pub linearizable: bool,
    pub encrypted_frames: u64,
    pub key_rotations: u64,
    pub gossip_converged: bool,
    pub phi_detected: bool,
    pub kills: u64,
    pub restarts: u64,
    pub partitions: u64,
    pub committed_entries: u64,
    pub merkle_repaired: usize,
    pub hints_replayed: usize,
    pub read_repairs: usize,
}

impl RealChaosReport {
    pub fn is_ok(&self) -> bool {
        self.violations == 0
            && self.linearizable
            && self.encrypted_frames > 0
            && self.key_rotations >= 2
            && self.gossip_converged
            && self.phi_detected
            && self.kills >= 1
            && self.restarts == self.kills
            && self.partitions >= 1
            && self.committed_entries >= 4
            && self.merkle_repaired >= 2
            && self.hints_replayed >= 1
            && self.read_repairs >= 1
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} nodes={} ticks={} violations={} linearizable={} encrypted_frames={} key_rotations={} gossip_converged={} phi_detected={} kills={} restarts={} partitions={} committed={} merkle_repaired={} hints_replayed={} read_repairs={}\n",
            self.seed,
            self.nodes,
            self.ticks,
            self.violations,
            self.linearizable,
            self.encrypted_frames,
            self.key_rotations,
            self.gossip_converged,
            self.phi_detected,
            self.kills,
            self.restarts,
            self.partitions,
            self.committed_entries,
            self.merkle_repaired,
            self.hints_replayed,
            self.read_repairs
        )
    }
}

fn encode_kv(key: &[u8], val: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(key.len() + val.len() + 1);
    out.push(key.len() as u8);
    out.extend_from_slice(key);
    out.extend_from_slice(val);
    out
}

fn decode_kv(cmd: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    if cmd.is_empty() {
        return None;
    }
    let klen = cmd[0] as usize;
    if 1 + klen > cmd.len() {
        return None;
    }
    Some((cmd[1..1 + klen].to_vec(), cmd[1 + klen..].to_vec()))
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

fn derive_key(rng: &mut Pcg32) -> [u8; 32] {
    let mut key = [0u8; 32];
    for chunk in key.chunks_exact_mut(8) {
        chunk.copy_from_slice(&rng.next_u64().to_le_bytes());
    }
    key
}

pub fn run_real_cluster_chaos(node_count: usize, seed: u64) -> Result<RealChaosReport, String> {
    let n_nodes = node_count.max(3);
    let mut rng = Pcg32::new(seed, 0x5631_5f43_4841_4f53);

    let mut dir = std::env::temp_dir();
    dir.push(format!("michi-v1-chaos-{}-{}", seed, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let mut net = TcpNetwork::new();
    net.enable_encryption(derive_key(&mut rng));

    let ids: Vec<NodeId> = (1..=(n_nodes as u64)).collect();
    let mut addrs = BTreeMap::new();
    for &id in &ids {
        let addr = net.bind_local(id).map_err(|e| e.to_string())?;
        addrs.insert(id, addr);
    }

    let mut gossip: Vec<GossipNode> = ids
        .iter()
        .map(|&id| GossipNode::new(id, addrs[&id].to_string()))
        .collect();
    for g in gossip.iter_mut().skip(1) {
        g.add_seed(1, addrs[&1].to_string());
    }
    for _ in 0..(n_nodes + 1) {
        let mut expected_msgs = 0usize;
        for i in 0..gossip.len() {
            let from = ids[i];
            let to = ids[(i + 1) % gossip.len()];
            let payload = gossip[i].encode_digest();
            if net.send_framed(from, to, MsgKind::Gossip, payload, 0) {
                expected_msgs += 1;
            }
            if from != 1 {
                let to_seed = gossip[i].encode_digest();
                if net.send_framed(from, 1, MsgKind::Gossip, to_seed, 0) {
                    expected_msgs += 1;
                }
            }
        }
        let delivered = net.recv_wait(expected_msgs, 200);
        for d in delivered {
            if let Some(entries) = GossipNode::decode_digest(&d.payload) {
                if let Some(target) = gossip.get_mut((d.to - 1) as usize) {
                    target.merge_digest(&entries);
                }
            }
        }
    }
    let gossip_converged = gossip.iter().all(|g| g.alive_ids() == ids);

    let mut phi = PhiAccrualDetector::new(16, 12.0);
    for step in 0..15u64 {
        phi.heartbeat(step * 100 + (step % 3) * 4);
    }
    let phi_detected = !phi.is_suspect(1500, 8.0) && phi.is_suspect(2200, 8.0);

    let wal_paths: BTreeMap<NodeId, PathBuf> = ids
        .iter()
        .map(|&id| (id, dir.join(format!("node-{}.wal", id))))
        .collect();

    let mut nodes: Vec<Option<RaftNode<WalRaftStore>>> = Vec::with_capacity(n_nodes);
    for &id in &ids {
        let peers: Vec<NodeId> = ids.iter().copied().filter(|&p| p != id).collect();
        let store = WalRaftStore::open(wal_paths[&id].to_string_lossy().as_bytes())
            .map_err(|e| format!("{:?}", e))?;
        let rcfg = RaftConfig {
            election_min: 8,
            election_max: 16,
            heartbeat_interval: 2,
            lease_margin: 2,
            seed: seed.wrapping_add(id * 53),
        };
        nodes.push(Some(RaftNode::new(id, peers, rcfg, store)));
    }

    let mut tracker = RaftInvariantTracker::new();
    let mut violations = 0u64;
    let mut kills = 0u64;
    let mut restarts = 0u64;
    let mut partitions = 0u64;
    let mut killed_node: Option<(NodeId, Tick)> = None;
    let mut partitioned_leader: Option<NodeId> = None;

    let mut history: History = Vec::new();
    let mut next_op_id = 1u64;
    let mut pending_puts: Vec<(u64, u64, u64, bool)> = Vec::new();
    let mut write_seq = 1u64;

    let total_ticks = 140usize;
    for tick in 1..=total_ticks {
        let now = tick as Tick;

        if tick == 45 || tick == 95 {
            let next_key = derive_key(&mut rng);
            let _ = net.rotate_key(next_key);
        }

        if tick == 55 {
            let leader = nodes
                .iter()
                .filter_map(|o| o.as_ref())
                .find(|n| n.role() == ConsensusRole::Leader)
                .map(|n| n.node_id());
            if let Some(lid) = leader {
                for &other in &ids {
                    if other != lid {
                        net.partition(lid, other, now + 22);
                    }
                }
                partitioned_leader = Some(lid);
                partitions += 1;
            }
        }
        if tick == 78 {
            if let Some(lid) = partitioned_leader.take() {
                for &other in &ids {
                    if other != lid {
                        net.heal(lid, other);
                    }
                }
            }
        }

        if tick == 88 {
            let victim = nodes
                .iter()
                .filter_map(|o| o.as_ref())
                .find(|n| n.role() != ConsensusRole::Leader)
                .map(|n| n.node_id())
                .unwrap_or(ids[n_nodes - 1]);
            nodes[(victim - 1) as usize] = None;
            killed_node = Some((victim, now + 14));
            kills += 1;
        }
        if let Some((victim, restart_tick)) = killed_node {
            if now >= restart_tick {
                let peers: Vec<NodeId> = ids.iter().copied().filter(|&p| p != victim).collect();
                let store = WalRaftStore::open(wal_paths[&victim].to_string_lossy().as_bytes())
                    .map_err(|e| format!("{:?}", e))?;
                let rcfg = RaftConfig {
                    election_min: 8,
                    election_max: 16,
                    heartbeat_interval: 2,
                    lease_margin: 2,
                    seed: seed.wrapping_add(victim * 71),
                };
                nodes[(victim - 1) as usize] =
                    Some(RaftNode::new_at(victim, peers, rcfg, store, now));
                killed_node = None;
                restarts += 1;
            }
        }

        let mut outgoing = Vec::new();
        for slot in &mut nodes {
            if let Some(node) = slot.as_mut() {
                outgoing.extend(node.tick(now));
            }
        }
        for d in outgoing {
            net.send_framed(d.from, d.to, MsgKind::Raft, d.payload, now);
        }

        let incoming = net.recv(now);
        let mut replies = Vec::new();
        for d in incoming {
            if let Some(node) = nodes[(d.to - 1) as usize].as_mut() {
                replies.extend(node.receive(d, now));
            }
        }
        for d in replies {
            net.send_framed(d.from, d.to, MsgKind::Raft, d.payload, now);
        }

        if tick % 12 == 0 && history.len() < 16 {
            let leader_idx = nodes
                .iter()
                .enumerate()
                .filter_map(|(i, o)| o.as_ref().map(|n| (i, n)))
                .filter(|(_, n)| n.role() == ConsensusRole::Leader)
                .max_by_key(|(_, n)| n.term())
                .map(|(i, _)| i);

            if let Some(li) = leader_idx {
                let key = format!("k{}", rng.below(3)).into_bytes();
                if rng.below(3) == 0 {
                    let node = nodes[li].as_ref().unwrap();
                    if node.read_lease_valid(now).is_some() {
                        let kv = eval_kv(node);
                        let observed = kv.get(&key).cloned();
                        let op_id = next_op_id;
                        next_op_id += 1;
                        history.push(Event::invoke(op_id, Op::Get(key)));
                        history.push(Event::respond(op_id, Reply::Get(observed)));
                    }
                } else {
                    let val = format!("v{}", write_seq).into_bytes();
                    write_seq += 1;
                    let cmd = encode_kv(&key, &val);
                    let node = nodes[li].as_mut().unwrap();
                    let term = node.term();
                    if let Some(idx) = node.propose(cmd) {
                        let op_id = next_op_id;
                        next_op_id += 1;
                        history.push(Event::invoke(op_id, Op::Put(key, val)));
                        pending_puts.push((op_id, idx, term, false));
                    }
                }
            }
        }

        let alive: Vec<&RaftNode<WalRaftStore>> =
            nodes.iter().filter_map(|o| o.as_ref()).collect();
        if tracker.verify_slice(&alive).is_err() {
            violations += 1;
        }

        for pending in &mut pending_puts {
            if !pending.3 && tracker.committed_term(pending.1) == Some(pending.2) {
                pending.3 = true;
                history.push(Event::respond(pending.0, Reply::Put));
            }
        }
    }

    let linearizable = check_kv(&history).is_linearizable();
    if !linearizable {
        violations += 1;
    }

    let committed_entries = nodes
        .iter()
        .filter_map(|o| o.as_ref())
        .map(|n| n.commit_index())
        .max()
        .unwrap_or(0);

    let mut primary_kv = nodes
        .iter()
        .filter_map(|o| o.as_ref())
        .max_by_key(|n| n.commit_index())
        .map(eval_kv)
        .unwrap_or_default();
    primary_kv.insert(b"ae_a".to_vec(), b"fresh_a".to_vec());
    primary_kv.insert(b"ae_b".to_vec(), b"fresh_b".to_vec());
    let mut lagging_kv = primary_kv.clone();
    lagging_kv.insert(b"ae_a".to_vec(), b"stale".to_vec());
    lagging_kv.remove(b"ae_b".as_slice());
    let merkle_repaired = merkle_repair(&primary_kv, &mut lagging_kv, 16);

    let mut hh = HintedHandoff::new();
    hh.enqueue(Hint {
        target: 3,
        key: b"hint_k".to_vec(),
        value: Some(b"hint_v".to_vec()),
        version: 5,
    });
    let mut r3_store = BTreeMap::new();
    let hints_replayed = hh.replay_into(3, &mut r3_store);

    let rr = plan_read_repair(&[
        (1, Some((b"latest".to_vec(), 10))),
        (2, Some((b"stale".to_vec(), 4))),
        (3, None),
    ]);
    let read_repairs = rr.repairs.len();

    let encrypted_frames = net.encrypted_frames();
    let key_rotations = net.key_rotations();

    drop(nodes);
    drop(net);
    let _ = std::fs::remove_dir_all(&dir);

    Ok(RealChaosReport {
        seed,
        nodes: n_nodes,
        ticks: total_ticks,
        violations,
        linearizable,
        encrypted_frames,
        key_rotations,
        gossip_converged,
        phi_detected,
        kills,
        restarts,
        partitions,
        committed_entries,
        merkle_repaired,
        hints_replayed,
        read_repairs,
    })
}

#[cfg(test)]
mod tests {
    use super::run_real_cluster_chaos;

    #[test]
    fn real_tcp_encrypted_raft_cluster_survives_kills_partitions_and_key_rotation() {
        let report = run_real_cluster_chaos(3, 42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
