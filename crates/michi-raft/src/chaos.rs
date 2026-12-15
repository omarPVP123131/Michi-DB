use std::collections::BTreeMap;

use michi_core::{Delivery, Digest, NodeId, Tick};
use michi_rng::Pcg32;
use michi_traits::{Consensus, ConsensusRole};
use michi_verify::{check_kv, Event, History, Op, Reply};

use crate::invariants::{InvariantViolation, RaftInvariantTracker};
use crate::node::{RaftConfig, RaftNode};
use crate::store::MemoryRaftStore;

const CHAOS_STREAM: u64 = 0x4348_414f_535f_5246;

#[derive(Clone, Copy, Debug)]
pub struct ChaosConfig {
    pub base_seed: u64,
    pub seeds: usize,
    pub nodes: u64,
    pub ticks_per_seed: usize,
    pub drop_pct: u64,
    pub dup_pct: u64,
    pub max_delay: Tick,
    pub max_clock_skew: Tick,
    pub snapshot_threshold: u64,
}

impl Default for ChaosConfig {
    fn default() -> Self {
        Self {
            base_seed: 42,
            seeds: 200,
            nodes: 5,
            ticks_per_seed: 350,
            drop_pct: 8,
            dup_pct: 5,
            max_delay: 4,
            max_clock_skew: 2,
            snapshot_threshold: 6,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChaosReport {
    pub base_seed: u64,
    pub seeds_run: usize,
    pub total_ticks: u64,
    pub invariant_checks: u64,
    pub violations: u64,
    pub failing_seed: Option<u64>,
    pub packets_sent: u64,
    pub packets_dropped: u64,
    pub packets_duplicated: u64,
    pub partitions_injected: u64,
    pub crashes_injected: u64,
    pub restarts_done: u64,
    pub snapshots_compacted: u64,
    pub entries_committed: u64,
    pub linearizable_seeds: usize,
    pub liveness_seeds: usize,
    pub digest: u64,
}

impl ChaosReport {
    pub fn is_ok(&self) -> bool {
        self.violations == 0
            && self.failing_seed.is_none()
            && self.linearizable_seeds == self.seeds_run
            && self.liveness_seeds == self.seeds_run
            && self.entries_committed > 0
            && self.partitions_injected > 0
            && self.crashes_injected > 0
            && self.restarts_done == self.crashes_injected
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} seeds={} ticks={} checks={} violations={} sent={} dropped={} dup={} partitions={} crashes={} restarts={} snapshots={} committed={} linearizable={}/{} liveness={}/{} digest={:016x}\n",
            self.base_seed,
            self.seeds_run,
            self.total_ticks,
            self.invariant_checks,
            self.violations,
            self.packets_sent,
            self.packets_dropped,
            self.packets_duplicated,
            self.partitions_injected,
            self.crashes_injected,
            self.restarts_done,
            self.snapshots_compacted,
            self.entries_committed,
            self.linearizable_seeds,
            self.seeds_run,
            self.liveness_seeds,
            self.seeds_run,
            self.digest
        )
    }
}

struct ChaosNet {
    inflight: Vec<Delivery>,
    blocked_links: BTreeMap<(NodeId, NodeId), Tick>,
    sent: u64,
    dropped: u64,
    duplicated: u64,
}

impl ChaosNet {
    fn new() -> Self {
        Self {
            inflight: Vec::new(),
            blocked_links: BTreeMap::new(),
            sent: 0,
            dropped: 0,
            duplicated: 0,
        }
    }

    fn is_blocked(&self, from: NodeId, to: NodeId, now: Tick) -> bool {
        self.blocked_links
            .get(&(from, to))
            .map(|&until| now < until)
            .unwrap_or(false)
    }

    fn block_one_way(&mut self, from: NodeId, to: NodeId, until: Tick) {
        self.blocked_links.insert((from, to), until);
    }

    fn block_both(&mut self, a: NodeId, b: NodeId, until: Tick) {
        self.block_one_way(a, b, until);
        self.block_one_way(b, a, until);
    }

    fn clear_partitions(&mut self) {
        self.blocked_links.clear();
    }

    fn send_batch(
        &mut self,
        msgs: Vec<Delivery>,
        now: Tick,
        cfg: &ChaosConfig,
        rng: &mut Pcg32,
        chaos_active: bool,
    ) {
        for mut msg in msgs {
            self.sent += 1;
            if self.is_blocked(msg.from, msg.to, now) {
                self.dropped += 1;
                continue;
            }
            if chaos_active && cfg.drop_pct > 0 && rng.below(100) < cfg.drop_pct {
                self.dropped += 1;
                continue;
            }
            let delay = if chaos_active {
                1 + rng.below(cfg.max_delay.max(1))
            } else {
                1
            };
            msg.at = now + delay;
            if chaos_active && cfg.dup_pct > 0 && rng.below(100) < cfg.dup_pct {
                let mut dup = msg.clone();
                dup.at = now + 1 + rng.below(cfg.max_delay.max(1) + 2);
                self.inflight.push(dup);
                self.duplicated += 1;
            }
            self.inflight.push(msg);
        }
    }

    fn drain_ready(&mut self, now: Tick) -> Vec<Delivery> {
        let mut ready = Vec::new();
        let mut rest = Vec::new();
        for d in self.inflight.drain(..) {
            if d.at <= now {
                ready.push(d);
            } else {
                rest.push(d);
            }
        }
        self.inflight = rest;
        ready
    }
}

struct NodeSlot {
    id: NodeId,
    peers: Vec<NodeId>,
    clock_offset: Tick,
    node: Option<RaftNode<MemoryRaftStore>>,
    persisted: Option<MemoryRaftStore>,
    restart_at: Option<Tick>,
    restart_count: u64,
}

fn encode_kv_cmd(key: &[u8], val: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(key.len() + val.len() + 2);
    out.push(key.len() as u8);
    out.extend_from_slice(key);
    out.extend_from_slice(val);
    out
}

fn decode_kv_cmd(cmd: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    if cmd.is_empty() {
        return None;
    }
    let klen = cmd[0] as usize;
    if 1 + klen > cmd.len() {
        return None;
    }
    Some((cmd[1..1 + klen].to_vec(), cmd[1 + klen..].to_vec()))
}

fn encode_kv_snapshot(map: &BTreeMap<Vec<u8>, Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(map.len() as u32).to_le_bytes());
    for (k, v) in map {
        out.push(k.len() as u8);
        out.push(v.len() as u8);
        out.extend_from_slice(k);
        out.extend_from_slice(v);
    }
    out
}

fn decode_kv_snapshot(data: &[u8]) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let mut map = BTreeMap::new();
    if data.len() < 4 {
        return map;
    }
    let mut cnt_b = [0u8; 4];
    cnt_b.copy_from_slice(&data[0..4]);
    let count = u32::from_le_bytes(cnt_b) as usize;
    let mut pos = 4usize;
    for _ in 0..count {
        if pos + 2 > data.len() {
            break;
        }
        let klen = data[pos] as usize;
        let vlen = data[pos + 1] as usize;
        pos += 2;
        if pos + klen + vlen > data.len() {
            break;
        }
        let k = data[pos..pos + klen].to_vec();
        let v = data[pos + klen..pos + klen + vlen].to_vec();
        pos += klen + vlen;
        map.insert(k, v);
    }
    map
}

fn eval_node_kv(node: &RaftNode<MemoryRaftStore>, up_to: u64) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let mut map = decode_kv_snapshot(&node.snapshot().data);
    for entry in node.log_entries() {
        if entry.index > up_to {
            break;
        }
        if entry.kind == crate::rpc::EntryKind::Normal {
            if let Some((k, v)) = decode_kv_cmd(&entry.command) {
                map.insert(k, v);
            }
        }
    }
    map
}

struct PendingClientPut {
    op_id: u64,
    index: u64,
    term: u64,
    done: bool,
}

struct SingleSeedOutcome {
    ticks: u64,
    checks: u64,
    violation: Option<InvariantViolation>,
    sent: u64,
    dropped: u64,
    duplicated: u64,
    partitions: u64,
    crashes: u64,
    restarts: u64,
    snapshots: u64,
    committed: u64,
    linearizable: bool,
    liveness: bool,
    fingerprint: u64,
}

fn run_single_seed(seed: u64, cfg: &ChaosConfig) -> SingleSeedOutcome {
    let mut rng = Pcg32::new(seed, CHAOS_STREAM);
    let ids: Vec<NodeId> = (1..=cfg.nodes).collect();
    let mut slots: Vec<NodeSlot> = Vec::with_capacity(cfg.nodes as usize);

    for &id in &ids {
        let peers: Vec<NodeId> = ids.iter().copied().filter(|&p| p != id).collect();
        let clock_offset = if cfg.max_clock_skew > 0 {
            rng.below(cfg.max_clock_skew + 1)
        } else {
            0
        };
        let rcfg = RaftConfig {
            election_min: 10,
            election_max: 20,
            heartbeat_interval: 3,
            lease_margin: cfg.max_clock_skew + 1,
            seed: seed.wrapping_add(id.wrapping_mul(31)),
        };
        slots.push(NodeSlot {
            id,
            peers: peers.clone(),
            clock_offset,
            node: Some(RaftNode::new(id, peers, rcfg, MemoryRaftStore::new())),
            persisted: None,
            restart_at: None,
            restart_count: 0,
        });
    }

    let mut net = ChaosNet::new();
    let mut tracker = RaftInvariantTracker::new();
    let mut violation: Option<InvariantViolation> = None;

    let mut partitions = 0u64;
    let mut crashes = 0u64;
    let mut restarts = 0u64;
    let mut snapshots = 0u64;

    let mut history: History = Vec::new();
    let mut next_op_id = 1u64;
    let mut pending_puts: Vec<PendingClientPut> = Vec::new();
    let mut put_seq = 1u64;

    let chaos_end = (cfg.ticks_per_seed * 7) / 10;

    for tick_idx in 1..=cfg.ticks_per_seed {
        let now = tick_idx as Tick;
        let chaos_active = tick_idx <= chaos_end;

        if tick_idx == chaos_end + 1 {
            net.clear_partitions();
            for slot in &mut slots {
                if slot.node.is_none() {
                    let store = slot.persisted.take().unwrap();
                    slot.restart_count += 1;
                    let rcfg = RaftConfig {
                        election_min: 10,
                        election_max: 20,
                        heartbeat_interval: 3,
                        lease_margin: cfg.max_clock_skew + 1,
                        seed: seed
                            .wrapping_add(slot.id.wrapping_mul(31))
                            .wrapping_add(slot.restart_count.wrapping_mul(97)),
                    };
                    slot.node = Some(RaftNode::new_at(
                        slot.id,
                        slot.peers.clone(),
                        rcfg,
                        store,
                        now + slot.clock_offset,
                    ));
                    slot.restart_at = None;
                    restarts += 1;
                }
            }
        }

        for slot in &mut slots {
            if let Some(at) = slot.restart_at {
                if now >= at && slot.node.is_none() {
                    let store = slot.persisted.take().unwrap();
                    slot.restart_count += 1;
                    let rcfg = RaftConfig {
                        election_min: 10,
                        election_max: 20,
                        heartbeat_interval: 3,
                        lease_margin: cfg.max_clock_skew + 1,
                        seed: seed
                            .wrapping_add(slot.id.wrapping_mul(31))
                            .wrapping_add(slot.restart_count.wrapping_mul(97)),
                    };
                    slot.node = Some(RaftNode::new_at(
                        slot.id,
                        slot.peers.clone(),
                        rcfg,
                        store,
                        now + slot.clock_offset,
                    ));
                    slot.restart_at = None;
                    restarts += 1;
                }
            }
        }

        if chaos_active && tick_idx >= 30 && tick_idx % 24 == 0 {
            let alive_ids: Vec<NodeId> = slots
                .iter()
                .filter(|s| s.node.is_some())
                .map(|s| s.id)
                .collect();
            let choice = rng.below(4);
            match choice {
                0 => {
                    let target = slots
                        .iter()
                        .filter_map(|s| s.node.as_ref())
                        .find(|n| n.role() == ConsensusRole::Leader)
                        .map(|n| n.node_id())
                        .unwrap_or(1 + rng.below(cfg.nodes));
                    let until = now + 16;
                    for &other in &ids {
                        if other != target {
                            net.block_both(target, other, until);
                        }
                    }
                    partitions += 1;
                }
                1 => {
                    let until = now + 18;
                    for &a in &[1u64, 2] {
                        for &b in &[3u64, 4, 5] {
                            if a <= cfg.nodes && b <= cfg.nodes {
                                net.block_both(a, b, until);
                            }
                        }
                    }
                    partitions += 1;
                }
                2 => {
                    let a = 1 + rng.below(cfg.nodes);
                    let mut b = 1 + rng.below(cfg.nodes);
                    if b == a {
                        b = (a % cfg.nodes) + 1;
                    }
                    net.block_one_way(a, b, now + 15);
                    partitions += 1;
                }
                _ => {
                    if alive_ids.len() > 3 {
                        let victim = alive_ids[rng.below(alive_ids.len() as u64) as usize];
                        if let Some(slot) = slots.iter_mut().find(|s| s.id == victim) {
                            if let Some(node) = slot.node.take() {
                                slot.persisted = Some(node.into_store());
                                slot.restart_at = Some(now + 14);
                                crashes += 1;
                            }
                        }
                    }
                }
            }
        }

        let mut outgoing = Vec::new();
        for slot in &mut slots {
            if let Some(node) = slot.node.as_mut() {
                let local_now = now + slot.clock_offset;
                outgoing.extend(node.tick(local_now));
            }
        }
        net.send_batch(outgoing, now, cfg, &mut rng, chaos_active);

        let ready = net.drain_ready(now);
        let mut replies = Vec::new();
        for msg in ready {
            if net.is_blocked(msg.from, msg.to, now) {
                net.dropped += 1;
                continue;
            }
            if let Some(slot) = slots.iter_mut().find(|s| s.id == msg.to) {
                if let Some(node) = slot.node.as_mut() {
                    let local_now = now + slot.clock_offset;
                    replies.extend(node.receive(msg, local_now));
                }
            }
        }
        net.send_batch(replies, now, cfg, &mut rng, chaos_active);

        if tick_idx % 14 == 0 && history.len() < 16 {
            let leader_pos = slots
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.node.as_ref().map(|n| (i, n)))
                .filter(|(_, n)| n.role() == ConsensusRole::Leader)
                .max_by_key(|(_, n)| n.term())
                .map(|(i, _)| i);

            if let Some(pos) = leader_pos {
                let key = format!("k{}", rng.below(3)).into_bytes();
                let do_get = rng.below(3) == 0;
                if do_get {
                    let local_now = now + slots[pos].clock_offset;
                    let node = slots[pos].node.as_ref().unwrap();
                    if let Some(ci) = node.read_lease_valid(local_now) {
                        let kv = eval_node_kv(node, ci);
                        let observed = kv.get(&key).cloned();
                        let op_id = next_op_id;
                        next_op_id += 1;
                        history.push(Event::invoke(op_id, Op::Get(key)));
                        history.push(Event::respond(op_id, Reply::Get(observed)));
                    }
                } else {
                    let val = format!("v{}", put_seq).into_bytes();
                    put_seq += 1;
                    let cmd = encode_kv_cmd(&key, &val);
                    let node = slots[pos].node.as_mut().unwrap();
                    let term = node.term();
                    if let Some(idx) = node.propose(cmd) {
                        let op_id = next_op_id;
                        next_op_id += 1;
                        history.push(Event::invoke(op_id, Op::Put(key, val)));
                        pending_puts.push(PendingClientPut {
                            op_id,
                            index: idx,
                            term,
                            done: false,
                        });
                    }
                }
            }
        }

        let alive_refs: Vec<&RaftNode<MemoryRaftStore>> =
            slots.iter().filter_map(|s| s.node.as_ref()).collect();
        if let Err(err) = tracker.verify_slice(&alive_refs) {
            violation = Some(err);
            break;
        }

        for pending in &mut pending_puts {
            if pending.done {
                continue;
            }
            if tracker.committed_term(pending.index) == Some(pending.term) {
                pending.done = true;
                history.push(Event::respond(pending.op_id, Reply::Put));
            }
        }

        for slot in &mut slots {
            if let Some(node) = slot.node.as_mut() {
                let ci = node.commit_index();
                let snap_idx = node.snapshot().last_included_index;
                if ci >= snap_idx + cfg.snapshot_threshold {
                    let kv = eval_node_kv(node, ci);
                    if node.compact_log(ci, encode_kv_snapshot(&kv)) {
                        snapshots += 1;
                    }
                }
            }
        }
    }

    let max_commit = slots
        .iter()
        .filter_map(|s| s.node.as_ref())
        .map(|n| n.commit_index())
        .max()
        .unwrap_or(0);

    let linearizable = check_kv(&history).is_linearizable();
    let liveness = max_commit > 0;

    let mut dig = Digest::new();
    dig.absorb_u64(seed);
    dig.absorb_u64(max_commit);
    dig.absorb_u64(net.sent);
    dig.absorb_u64(net.dropped);
    dig.absorb_u64(crashes);
    dig.absorb_u64(snapshots);

    SingleSeedOutcome {
        ticks: cfg.ticks_per_seed as u64,
        checks: tracker.checks(),
        violation,
        sent: net.sent,
        dropped: net.dropped,
        duplicated: net.duplicated,
        partitions,
        crashes,
        restarts,
        snapshots,
        committed: max_commit,
        linearizable,
        liveness,
        fingerprint: dig.finish(),
    }
}

pub fn run_chaos_suite(cfg: ChaosConfig) -> ChaosReport {
    let mut rng = Pcg32::new(cfg.base_seed, 0x5355_4954_455f_5331);
    let mut digest = Digest::new();

    let mut total_ticks = 0u64;
    let mut invariant_checks = 0u64;
    let mut violations = 0u64;
    let mut failing_seed = None;
    let mut packets_sent = 0u64;
    let mut packets_dropped = 0u64;
    let mut packets_duplicated = 0u64;
    let mut partitions_injected = 0u64;
    let mut crashes_injected = 0u64;
    let mut restarts_done = 0u64;
    let mut snapshots_compacted = 0u64;
    let mut entries_committed = 0u64;
    let mut linearizable_seeds = 0usize;
    let mut liveness_seeds = 0usize;

    for _ in 0..cfg.seeds {
        let seed = rng.next_u64();
        let outcome = run_single_seed(seed, &cfg);
        total_ticks += outcome.ticks;
        invariant_checks += outcome.checks;
        packets_sent += outcome.sent;
        packets_dropped += outcome.dropped;
        packets_duplicated += outcome.duplicated;
        partitions_injected += outcome.partitions;
        crashes_injected += outcome.crashes;
        restarts_done += outcome.restarts;
        snapshots_compacted += outcome.snapshots;
        entries_committed += outcome.committed;
        if outcome.linearizable {
            linearizable_seeds += 1;
        }
        if outcome.liveness {
            liveness_seeds += 1;
        }
        if outcome.violation.is_some() || !outcome.linearizable {
            violations += 1;
            if failing_seed.is_none() {
                failing_seed = Some(seed);
            }
        }
        digest.absorb_u64(outcome.fingerprint);
    }

    ChaosReport {
        base_seed: cfg.base_seed,
        seeds_run: cfg.seeds,
        total_ticks,
        invariant_checks,
        violations,
        failing_seed,
        packets_sent,
        packets_dropped,
        packets_duplicated,
        partitions_injected,
        crashes_injected,
        restarts_done,
        snapshots_compacted,
        entries_committed,
        linearizable_seeds,
        liveness_seeds,
        digest: digest.finish(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::RaftRpc;

    #[test]
    fn fifty_chaos_seeds_preserve_all_five_invariants_and_linearizability() {
        let cfg = ChaosConfig {
            base_seed: 42,
            seeds: 50,
            ..ChaosConfig::default()
        };
        let report = run_chaos_suite(cfg);
        assert!(report.is_ok(), "{}", report.render());
    }

    #[test]
    fn chaos_simulator_is_strictly_deterministic() {
        let cfg = ChaosConfig {
            base_seed: 7,
            seeds: 12,
            ..ChaosConfig::default()
        };
        let a = run_chaos_suite(cfg);
        let b = run_chaos_suite(cfg);
        assert_eq!(a, b);
    }

    #[test]
    fn restarted_node_never_double_votes_in_same_term() {
        let store = MemoryRaftStore::new();
        let mut node = RaftNode::new(1, vec![2, 3], RaftConfig::default(), store);
        let rv_from_2 = Delivery {
            from: 2,
            to: 1,
            at: 1,
            payload: RaftRpc::RequestVote {
                term: 5,
                candidate_id: 2,
                last_log_index: 0,
                last_log_term: 0,
            }
            .encode(),
        };
        let r1 = node.receive(rv_from_2, 1);
        assert_eq!(
            RaftRpc::decode(&r1[0].payload),
            Some(RaftRpc::RequestVoteResp {
                term: 5,
                vote_granted: true
            })
        );

        let disk = node.into_store();
        let mut restarted = RaftNode::new_at(1, vec![2, 3], RaftConfig::default(), disk, 2);
        let rv_from_3 = Delivery {
            from: 3,
            to: 1,
            at: 2,
            payload: RaftRpc::RequestVote {
                term: 5,
                candidate_id: 3,
                last_log_index: 0,
                last_log_term: 0,
            }
            .encode(),
        };
        let r2 = restarted.receive(rv_from_3, 2);
        assert_eq!(
            RaftRpc::decode(&r2[0].payload),
            Some(RaftRpc::RequestVoteResp {
                term: 5,
                vote_granted: false
            })
        );
    }
}
