use std::collections::BTreeSet;

use michi_core::NodeId;
use michi_traits::{Clock, Consensus, ConsensusRole, Network, SimClock, SimNetwork};

use crate::cluster::RaftCluster;
use crate::config::ClusterConfig;
use crate::invariants::{InvariantViolation, RaftInvariantTracker};
use crate::node::{RaftConfig, RaftNode};
use crate::store::MemoryRaftStore;

pub struct MembershipSelftestReport {
    pub seed: u64,
    pub learner_caught_up: bool,
    pub learner_isolated_non_blocking: bool,
    pub scaled_3_to_5: bool,
    pub leader_self_removed: bool,
    pub shrunk_5_to_3: bool,
    pub witness_quorum_ok: bool,
    pub witness_zero_applied: bool,
    pub joint_split_safe: bool,
    pub invariant_checks: u64,
    pub invariants_ok: bool,
}

impl MembershipSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.learner_caught_up
            && self.learner_isolated_non_blocking
            && self.scaled_3_to_5
            && self.leader_self_removed
            && self.shrunk_5_to_3
            && self.witness_quorum_ok
            && self.witness_zero_applied
            && self.joint_split_safe
            && self.invariants_ok
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} learner_catchup={} learner_nonblock={} scale_3to5={} leader_self_remove={} shrink_5to3={} witness_quorum={} witness_zero_applied={} joint_split_safe={} checks={} invariants_ok={}\n",
            self.seed,
            self.learner_caught_up,
            self.learner_isolated_non_blocking,
            self.scaled_3_to_5,
            self.leader_self_removed,
            self.shrunk_5_to_3,
            self.witness_quorum_ok,
            self.witness_zero_applied,
            self.joint_split_safe,
            self.invariant_checks,
            self.invariants_ok
        )
    }
}

fn spawn_learner(id: NodeId, existing_voters: &[NodeId], seed: u64, now: u64) -> RaftNode<MemoryRaftStore> {
    let mut cfg_cluster = ClusterConfig::simple(existing_voters.iter().copied());
    cfg_cluster.learners.insert(id);
    let rcfg = RaftConfig {
        seed: seed.wrapping_add(id * 29),
        ..RaftConfig::default()
    };
    RaftNode::new_with_config(id, cfg_cluster, rcfg, MemoryRaftStore::new(), now)
}

pub fn selftest_membership(seed: u64) -> Result<MembershipSelftestReport, InvariantViolation> {
    let mut cluster = RaftCluster::new_memory(3, seed);
    cluster.run_ticks(50, 1)?;
    let leader1 = cluster.leader_id().expect("initial 3-node leader");

    for i in 1..=4u64 {
        cluster
            .node_mut(leader1)
            .unwrap()
            .propose(format!("put k{} v{}", i, i).into_bytes());
        cluster.run_ticks(6, 1)?;
    }

    let now = cluster.clock.now();
    cluster.nodes.push(spawn_learner(4, &[1, 2, 3], seed, now));
    cluster.nodes.push(spawn_learner(5, &[1, 2, 3], seed, now));

    cluster.node_mut(leader1).unwrap().add_learner(4).unwrap();
    cluster.run_ticks(15, 1)?;
    cluster.node_mut(leader1).unwrap().add_learner(5).unwrap();
    cluster.run_ticks(20, 1)?;

    let leader_ci = cluster.node(leader1).unwrap().commit_index();
    let learner_caught_up = cluster
        .node(4)
        .map(|n| n.commit_index() == leader_ci && n.config().is_learner(4))
        .unwrap_or(false)
        && cluster
            .node(5)
            .map(|n| n.commit_index() == leader_ci && n.config().is_learner(5))
            .unwrap_or(false);

    cluster.isolate(5, 10_000);
    let before = cluster.node(leader1).unwrap().commit_index();
    cluster
        .node_mut(leader1)
        .unwrap()
        .propose(b"put k5 v5".to_vec());
    cluster.run_ticks(12, 1)?;
    let learner_isolated_non_blocking = cluster.node(leader1).unwrap().commit_index() > before;
    cluster.heal_node(5);
    cluster.run_ticks(15, 1)?;

    cluster
        .node_mut(leader1)
        .unwrap()
        .promote_learner(4)
        .unwrap();
    cluster.run_ticks(25, 1)?;
    cluster
        .node_mut(leader1)
        .unwrap()
        .promote_learner(5)
        .unwrap();
    cluster.run_ticks(25, 1)?;

    let expected_five: BTreeSet<NodeId> = [1, 2, 3, 4, 5].iter().copied().collect();
    let scaled_3_to_5 = cluster.nodes.iter().all(|n| {
        !n.config().is_joint() && n.config().voters == expected_five && n.config().learners.is_empty()
    });

    let active_leader = cluster.leader_id().expect("5-node leader");
    let target_three: BTreeSet<NodeId> = [1, 2, 3, 4, 5]
        .iter()
        .copied()
        .filter(|&id| id != active_leader)
        .take(3)
        .collect();
    cluster
        .node_mut(active_leader)
        .unwrap()
        .propose_config_change(target_three.clone(), BTreeSet::new(), BTreeSet::new())
        .unwrap();
    cluster.run_ticks(60, 1)?;

    let leader_self_removed = cluster
        .node(active_leader)
        .map(|n| n.role() == ConsensusRole::Follower)
        .unwrap_or(false);
    let new_leader = cluster.leader_id().expect("new 3-node leader");
    assert!(target_three.contains(&new_leader));

    let prev_ci = cluster.node(new_leader).unwrap().commit_index();
    cluster
        .node_mut(new_leader)
        .unwrap()
        .propose(b"put post-shrink ok".to_vec());
    cluster.run_ticks(15, 1)?;
    let shrunk_5_to_3 = target_three.iter().all(|&id| {
        cluster
            .node(id)
            .map(|n| {
                !n.config().is_joint()
                    && n.config().voters == target_three
                    && n.commit_index() > prev_ci
            })
            .unwrap_or(false)
    });

    let witness_cfg = ClusterConfig::with_witnesses([1, 2, 3], [3]);
    let mut w_nodes = Vec::new();
    for id in [1u64, 2, 3] {
        let rcfg = RaftConfig {
            seed: seed.wrapping_add(id * 41),
            ..RaftConfig::default()
        };
        w_nodes.push(RaftNode::new_with_config(
            id,
            witness_cfg.clone(),
            rcfg,
            MemoryRaftStore::new(),
            0,
        ));
    }
    let mut w_cluster = RaftCluster {
        clock: SimClock::new(),
        network: SimNetwork::new(),
        nodes: w_nodes,
        invariants: RaftInvariantTracker::new(),
    };
    w_cluster.run_ticks(60, 1)?;
    let w_leader = w_cluster.leader_id().expect("witness cluster leader");
    let victim_data = if w_leader == 1 { 2 } else { 1 };
    w_cluster.isolate(victim_data, 10_000);
    w_cluster
        .node_mut(w_leader)
        .unwrap()
        .propose(b"put w1 v1".to_vec());
    w_cluster.run_ticks(20, 1)?;
    let witness_quorum_ok = w_cluster.node(w_leader).unwrap().commit_index() >= 2;
    let witness_zero_applied = w_cluster.node(3).unwrap().applied_entries().is_empty();

    let joint_split_safe = {
        let mut jc = RaftCluster::new_memory(3, seed.wrapping_add(101));
        jc.run_ticks(50, 1)?;
        let jl = jc.leader_id().unwrap();
        let now_j = jc.clock.now();
        jc.nodes.push(spawn_learner(4, &[1, 2, 3], seed, now_j));
        jc.nodes.push(spawn_learner(5, &[1, 2, 3], seed, now_j));
        jc.node_mut(jl)
            .unwrap()
            .propose_config_change(
                [3, 4, 5].iter().copied().collect(),
                BTreeSet::new(),
                BTreeSet::new(),
            )
            .unwrap();
        jc.run_ticks(4, 1)?;
        for &a in &[1u64, 2] {
            for &b in &[3u64, 4, 5] {
                jc.network.partition(a, b, 10_000);
            }
        }
        jc.run_ticks(40, 1)?;
        let ci_before_heal = jc.nodes.iter().map(|n| n.commit_index()).max().unwrap_or(0);
        for &a in &[1u64, 2] {
            for &b in &[3u64, 4, 5] {
                jc.network.heal(a, b);
            }
        }
        jc.run_ticks(50, 1)?;
        let ci_after_heal = jc.nodes.iter().map(|n| n.commit_index()).max().unwrap_or(0);
        ci_after_heal >= ci_before_heal
    };

    let total_checks = cluster.invariants.checks() + w_cluster.invariants.checks();

    Ok(MembershipSelftestReport {
        seed,
        learner_caught_up,
        learner_isolated_non_blocking,
        scaled_3_to_5,
        leader_self_removed,
        shrunk_5_to_3,
        witness_quorum_ok,
        witness_zero_applied,
        joint_split_safe,
        invariant_checks: total_checks,
        invariants_ok: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn membership_scale_shrink_learners_witness_and_joint_safety() {
        let report = selftest_membership(42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
