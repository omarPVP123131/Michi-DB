use michi_core::{Delivery, NodeId, Tick};
use michi_traits::{Clock, Consensus, ConsensusRole, Network, SimClock, SimNetwork};

use crate::invariants::{InvariantViolation, RaftInvariantTracker};
use crate::node::{RaftConfig, RaftNode};
use crate::store::{MemoryRaftStore, RaftStore, WalRaftStore};

pub struct RaftCluster<S: RaftStore> {
    pub clock: SimClock,
    pub network: SimNetwork,
    pub nodes: Vec<RaftNode<S>>,
    pub invariants: RaftInvariantTracker,
}

impl RaftCluster<MemoryRaftStore> {
    pub fn new_memory(node_count: u64, seed: u64) -> Self {
        let ids: Vec<NodeId> = (1..=node_count).collect();
        let mut nodes = Vec::with_capacity(node_count as usize);
        for &id in &ids {
            let peers: Vec<NodeId> = ids.iter().copied().filter(|&p| p != id).collect();
            let cfg = RaftConfig {
                seed: seed.wrapping_add(id * 17),
                ..RaftConfig::default()
            };
            nodes.push(RaftNode::new(id, peers, cfg, MemoryRaftStore::new()));
        }
        Self {
            clock: SimClock::new(),
            network: SimNetwork::new(),
            nodes,
            invariants: RaftInvariantTracker::new(),
        }
    }
}

impl<S: RaftStore> RaftCluster<S> {
    pub fn step(&mut self, delay: Tick) -> Result<(), InvariantViolation> {
        self.clock.advance(1);
        let now = self.clock.now();

        let mut outgoing = Vec::new();
        for node in &mut self.nodes {
            outgoing.extend(node.tick(now));
        }
        self.enqueue(outgoing, now, delay);

        let ready = self.network.recv(now);
        let mut replies = Vec::new();
        for msg in ready {
            if self.network.blocked(msg.from, msg.to, now) {
                continue;
            }
            if let Some(target) = self.nodes.iter_mut().find(|n| n.node_id() == msg.to) {
                replies.extend(target.receive(msg, now));
            }
        }
        self.enqueue(replies, now, delay);
        self.invariants.verify(&self.nodes)
    }

    pub fn enqueue(&mut self, messages: Vec<Delivery>, now: Tick, delay: Tick) {
        for mut msg in messages {
            if !self.network.blocked(msg.from, msg.to, now) {
                msg.at = now.wrapping_add(delay);
                self.network.send(msg);
            }
        }
    }

    pub fn run_ticks(&mut self, ticks: usize, delay: Tick) -> Result<(), InvariantViolation> {
        for _ in 0..ticks {
            self.step(delay)?;
        }
        Ok(())
    }

    pub fn leader_id(&self) -> Option<NodeId> {
        let mut best: Option<(u64, NodeId)> = None;
        for node in &self.nodes {
            if node.role() == ConsensusRole::Leader {
                match best {
                    None => best = Some((node.term(), node.node_id())),
                    Some((t, _)) if node.term() > t => best = Some((node.term(), node.node_id())),
                    _ => {}
                }
            }
        }
        best.map(|(_, id)| id)
    }

    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut RaftNode<S>> {
        self.nodes.iter_mut().find(|n| n.node_id() == id)
    }

    pub fn node(&self, id: NodeId) -> Option<&RaftNode<S>> {
        self.nodes.iter().find(|n| n.node_id() == id)
    }

    pub fn isolate(&mut self, id: NodeId, until: Tick) {
        let others: Vec<NodeId> = self
            .nodes
            .iter()
            .map(|n| n.node_id())
            .filter(|&x| x != id)
            .collect();
        for other in others {
            self.network.partition(id, other, until);
        }
    }

    pub fn heal_node(&mut self, id: NodeId) {
        let others: Vec<NodeId> = self
            .nodes
            .iter()
            .map(|n| n.node_id())
            .filter(|&x| x != id)
            .collect();
        for other in others {
            self.network.heal(id, other);
        }
    }
}

pub struct RaftSelftestReport {
    pub seed: u64,
    pub nodes: usize,
    pub initial_leader: NodeId,
    pub failover_leader: NodeId,
    pub final_term: u64,
    pub committed_entries: u64,
    pub snapshot_installed: bool,
    pub lease_ok: bool,
    pub read_index_ok: bool,
    pub wal_persistence_ok: bool,
    pub invariant_checks: u64,
    pub invariants_ok: bool,
}

impl RaftSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.invariants_ok
            && self.initial_leader != 0
            && self.failover_leader != 0
            && self.failover_leader != self.initial_leader
            && self.committed_entries >= 14
            && self.snapshot_installed
            && self.lease_ok
            && self.read_index_ok
            && self.wal_persistence_ok
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} nodes={} leader={}->{} term={} committed={} snapshot_installed={} lease_ok={} read_index_ok={} wal_persist={} invariant_checks={} invariants_ok={}\n",
            self.seed,
            self.nodes,
            self.initial_leader,
            self.failover_leader,
            self.final_term,
            self.committed_entries,
            self.snapshot_installed,
            self.lease_ok,
            self.read_index_ok,
            self.wal_persistence_ok,
            self.invariant_checks,
            self.invariants_ok
        )
    }
}

pub fn selftest_raft(seed: u64, wal_path: &[u8]) -> Result<RaftSelftestReport, InvariantViolation> {
    let mut cluster = RaftCluster::new_memory(5, seed);
    cluster.run_ticks(60, 1)?;
    let initial_leader = cluster.leader_id().unwrap_or(0);
    assert!(initial_leader != 0);

    let lagging_id = if initial_leader == 5 { 4 } else { 5 };
    cluster.isolate(lagging_id, 10_000);

    for i in 1..=10u64 {
        let cmd = format!("put k{} v{}", i, i).into_bytes();
        cluster.node_mut(initial_leader).unwrap().propose(cmd);
        cluster.run_ticks(8, 1)?;
    }

    for node in &mut cluster.nodes {
        if node.node_id() != lagging_id {
            let _ = node.compact_log(8, b"state-at-8".to_vec());
        }
    }

    cluster.heal_node(lagging_id);
    cluster.run_ticks(35, 1)?;
    let snapshot_installed = cluster
        .node(lagging_id)
        .map(|n| {
            n.snapshot().last_included_index == 8
                && n.snapshot().data == b"state-at-8"
                && n.commit_index() >= 10
        })
        .unwrap_or(false);

    let active_leader = cluster.leader_id().unwrap_or(initial_leader);
    let now_before_part = cluster.clock.now();
    let lease_before_part = cluster
        .node(active_leader)
        .and_then(|n| n.read_lease_valid(now_before_part))
        .is_some();

    cluster.isolate(active_leader, 10_000);
    cluster.node_mut(active_leader).unwrap().propose(b"uncommitted-isolated".to_vec());
    cluster.run_ticks(45, 1)?;

    let now_isolated = cluster.clock.now();
    let old_lease_expired = cluster
        .node(active_leader)
        .and_then(|n| n.read_lease_valid(now_isolated))
        .is_none();

    let failover_leader = cluster.leader_id().unwrap_or(0);
    assert!(failover_leader != 0 && failover_leader != active_leader);

    for i in 11..=14u64 {
        let cmd = format!("put k{} v{}", i, i).into_bytes();
        cluster.node_mut(failover_leader).unwrap().propose(cmd);
        cluster.run_ticks(8, 1)?;
    }

    let now_new = cluster.clock.now();
    let new_lease_valid = cluster
        .node(failover_leader)
        .and_then(|n| n.read_lease_valid(now_new))
        .is_some();
    let lease_ok = lease_before_part && old_lease_expired && new_lease_valid;

    let read_msgs = cluster
        .node_mut(failover_leader)
        .unwrap()
        .request_read_index(77, now_new)
        .unwrap_or_default();
    cluster.enqueue(read_msgs, now_new, 1);
    cluster.run_ticks(10, 1)?;
    let confirmed = cluster
        .node_mut(failover_leader)
        .unwrap()
        .take_confirmed_reads();
    let read_index_ok = confirmed.iter().any(|&(id, idx)| id == 77 && idx >= 14);

    cluster.heal_node(active_leader);
    cluster.run_ticks(30, 1)?;

    let old_stepped_down = cluster
        .node(active_leader)
        .map(|n| n.role() == ConsensusRole::Follower && n.commit_index() >= 14)
        .unwrap_or(false);
    assert!(old_stepped_down);

    let _ = std::fs::remove_file(String::from_utf8_lossy(wal_path).as_ref());
    let wal_persistence_ok = {
        let store = WalRaftStore::open(wal_path).unwrap();
        let mut node = RaftNode::new(1, vec![2, 3], RaftConfig::default(), store);
        let _ = node.tick(25);
        let saved_term = node.term();
        let saved_vote = node.voted_for();
        drop(node);

        let reopened = WalRaftStore::open(wal_path).unwrap();
        let node2 = RaftNode::new(1, vec![2, 3], RaftConfig::default(), reopened);
        node2.term() == saved_term && node2.voted_for() == saved_vote && saved_term >= 1
    };
    let _ = std::fs::remove_file(String::from_utf8_lossy(wal_path).as_ref());

    let final_term = cluster.node(failover_leader).unwrap().term();
    let committed_entries = cluster.node(failover_leader).unwrap().commit_index();
    let invariant_checks = cluster.invariants.checks();

    Ok(RaftSelftestReport {
        seed,
        nodes: 5,
        initial_leader: active_leader,
        failover_leader,
        final_term,
        committed_entries,
        snapshot_installed,
        lease_ok,
        read_index_ok,
        wal_persistence_ok,
        invariant_checks,
        invariants_ok: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_node_election_and_replication() {
        let mut cluster = RaftCluster::new_memory(3, 7);
        cluster.run_ticks(50, 1).unwrap();
        let leader = cluster.leader_id().expect("expected elected leader");
        let idx = cluster
            .node_mut(leader)
            .unwrap()
            .propose(b"set a=1".to_vec())
            .unwrap();
        assert!(idx >= 2);
        cluster.run_ticks(15, 1).unwrap();
        for node in &cluster.nodes {
            assert_eq!(node.commit_index(), idx);
            assert_eq!(node.applied_entries().len(), 1);
            assert_eq!(node.applied_entries()[0].command, b"set a=1");
        }
    }

    #[test]
    fn selftest_raft_verifies_failover_snapshot_leases_and_invariants() {
        let path = format!("/tmp/michi-raft-selftest-{}.wal", std::process::id()).into_bytes();
        let report = selftest_raft(42, &path).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
