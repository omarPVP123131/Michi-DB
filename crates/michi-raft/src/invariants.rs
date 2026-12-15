use std::collections::BTreeMap;

use michi_core::NodeId;
use michi_traits::{Consensus, ConsensusRole};

use crate::node::RaftNode;
use crate::store::RaftStore;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InvariantViolation {
    ElectionSafety {
        term: u64,
        first_leader: NodeId,
        second_leader: NodeId,
    },
    LeaderAppendOnly {
        leader: NodeId,
        term: u64,
        index: u64,
    },
    LogMatching {
        node_a: NodeId,
        node_b: NodeId,
        index: u64,
    },
    LeaderCompleteness {
        leader: NodeId,
        term: u64,
        missing_index: u64,
    },
    StateMachineSafety {
        index: u64,
        node: NodeId,
    },
}

#[derive(Default)]
pub struct RaftInvariantTracker {
    leaders_per_term: BTreeMap<u64, NodeId>,
    leader_logs: BTreeMap<(NodeId, u64), BTreeMap<u64, u64>>,
    committed: BTreeMap<u64, (u64, Vec<u8>)>,
    checks: u64,
}

impl RaftInvariantTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn checks(&self) -> u64 {
        self.checks
    }

    pub fn committed_count(&self) -> usize {
        self.committed.len()
    }

    pub fn committed_term(&self, index: u64) -> Option<u64> {
        self.committed.get(&index).map(|(t, _)| *t)
    }

    pub fn verify<S: RaftStore>(&mut self, nodes: &[RaftNode<S>]) -> Result<(), InvariantViolation> {
        let refs: Vec<&RaftNode<S>> = nodes.iter().collect();
        self.verify_slice(&refs)
    }

    pub fn verify_slice<S: RaftStore>(
        &mut self,
        nodes: &[&RaftNode<S>],
    ) -> Result<(), InvariantViolation> {
        self.checks += 1;

        for &node in nodes {
            if node.role() == ConsensusRole::Leader {
                let term = node.term();
                let id = node.node_id();
                if let Some(&prev) = self.leaders_per_term.get(&term) {
                    if prev != id {
                        return Err(InvariantViolation::ElectionSafety {
                            term,
                            first_leader: prev,
                            second_leader: id,
                        });
                    }
                } else {
                    self.leaders_per_term.insert(term, id);
                }

                let recorded = self
                    .leader_logs
                    .entry((id, term))
                    .or_insert_with(BTreeMap::new);
                let snap_idx = node.snapshot().last_included_index;
                for (&idx, &old_t) in recorded.iter() {
                    if idx > snap_idx && node.term_at(idx) != Some(old_t) {
                        return Err(InvariantViolation::LeaderAppendOnly {
                            leader: id,
                            term,
                            index: idx,
                        });
                    }
                }
                for entry in node.log_entries() {
                    recorded.insert(entry.index, entry.term);
                }

                for (&cidx, &(cterm, _)) in &self.committed {
                    if term >= cterm && cidx > snap_idx && node.term_at(cidx) != Some(cterm) {
                        return Err(InvariantViolation::LeaderCompleteness {
                            leader: id,
                            term,
                            missing_index: cidx,
                        });
                    }
                }
            }

            let ci = node.commit_index();
            for entry in node.log_entries() {
                if entry.index <= ci {
                    match self.committed.get(&entry.index) {
                        Some((t, cmd)) => {
                            if *t != entry.term || *cmd != entry.command {
                                return Err(InvariantViolation::StateMachineSafety {
                                    index: entry.index,
                                    node: node.node_id(),
                                });
                            }
                        }
                        None => {
                            self.committed
                                .insert(entry.index, (entry.term, entry.command.clone()));
                        }
                    }
                }
            }
        }

        for i in 0..nodes.len() {
            for j in (i + 1)..nodes.len() {
                let a = nodes[i];
                let b = nodes[j];
                let max_idx = a.last_log_index().min(b.last_log_index());
                let min_idx = a
                    .snapshot()
                    .last_included_index
                    .max(b.snapshot().last_included_index)
                    + 1;
                let mut matched_high = false;
                for idx in (min_idx..=max_idx).rev() {
                    let ta = a.term_at(idx);
                    let tb = b.term_at(idx);
                    if ta.is_some() && ta == tb {
                        matched_high = true;
                    } else if matched_high {
                        return Err(InvariantViolation::LogMatching {
                            node_a: a.node_id(),
                            node_b: b.node_id(),
                            index: idx,
                        });
                    }
                }
            }
        }

        Ok(())
    }
}
