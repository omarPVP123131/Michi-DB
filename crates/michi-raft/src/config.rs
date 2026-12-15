use std::collections::{BTreeMap, BTreeSet};

use michi_core::{NodeId, Tick};
use michi_wal::{decode_u64, encode_u64};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClusterConfig {
    pub voters: BTreeSet<NodeId>,
    pub next_voters: Option<BTreeSet<NodeId>>,
    pub learners: BTreeSet<NodeId>,
    pub witnesses: BTreeSet<NodeId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigChangeError {
    NotLeader,
    ChangeInProgress,
    EmptyVoters,
    UnknownLearner,
}

fn has_simple_majority(group: &BTreeSet<NodeId>, acked: &BTreeSet<NodeId>) -> bool {
    if group.is_empty() {
        return false;
    }
    let count = group.iter().filter(|id| acked.contains(*id)).count();
    count * 2 > group.len()
}

fn majority_u64(group: &BTreeSet<NodeId>, values: &BTreeMap<NodeId, u64>) -> Option<u64> {
    if group.is_empty() {
        return None;
    }
    let needed = group.len() / 2 + 1;
    let mut vals: Vec<u64> = group
        .iter()
        .filter_map(|id| values.get(id).copied())
        .collect();
    if vals.len() < needed {
        return None;
    }
    vals.sort_unstable_by(|a, b| b.cmp(a));
    Some(vals[needed - 1])
}

fn encode_set(out: &mut Vec<u8>, set: &BTreeSet<NodeId>) {
    out.extend_from_slice(&encode_u64(set.len() as u64));
    for &id in set {
        out.extend_from_slice(&encode_u64(id));
    }
}

fn decode_set(data: &[u8], pos: &mut usize) -> Option<BTreeSet<NodeId>> {
    let (count, u) = decode_u64(&data[*pos..]).ok()?;
    *pos += u;
    let mut set = BTreeSet::new();
    for _ in 0..count {
        let (id, ui) = decode_u64(&data[*pos..]).ok()?;
        *pos += ui;
        set.insert(id);
    }
    Some(set)
}

impl ClusterConfig {
    pub fn simple(voters: impl IntoIterator<Item = NodeId>) -> Self {
        Self {
            voters: voters.into_iter().collect(),
            next_voters: None,
            learners: BTreeSet::new(),
            witnesses: BTreeSet::new(),
        }
    }

    pub fn with_witnesses(
        voters: impl IntoIterator<Item = NodeId>,
        witnesses: impl IntoIterator<Item = NodeId>,
    ) -> Self {
        Self {
            voters: voters.into_iter().collect(),
            next_voters: None,
            learners: BTreeSet::new(),
            witnesses: witnesses.into_iter().collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.voters.is_empty()
    }

    pub fn is_joint(&self) -> bool {
        self.next_voters.is_some()
    }

    pub fn is_voter(&self, id: NodeId) -> bool {
        self.voters.contains(&id)
            || self
                .next_voters
                .as_ref()
                .map(|n| n.contains(&id))
                .unwrap_or(false)
    }

    pub fn is_learner(&self, id: NodeId) -> bool {
        self.learners.contains(&id) && !self.is_voter(id)
    }

    pub fn is_witness(&self, id: NodeId) -> bool {
        self.witnesses.contains(&id)
    }

    pub fn is_single_voter(&self, id: NodeId) -> bool {
        self.next_voters.is_none() && self.voters.len() == 1 && self.voters.contains(&id)
    }

    pub fn all_voters(&self, exclude: NodeId) -> Vec<NodeId> {
        let mut set = self.voters.clone();
        if let Some(ref next) = self.next_voters {
            for &id in next {
                set.insert(id);
            }
        }
        set.remove(&exclude);
        set.into_iter().collect()
    }

    pub fn all_peers(&self, exclude: NodeId) -> Vec<NodeId> {
        let mut set = self.voters.clone();
        if let Some(ref next) = self.next_voters {
            for &id in next {
                set.insert(id);
            }
        }
        for &id in &self.learners {
            set.insert(id);
        }
        set.remove(&exclude);
        set.into_iter().collect()
    }

    pub fn has_quorum(&self, acked: &BTreeSet<NodeId>) -> bool {
        if !has_simple_majority(&self.voters, acked) {
            return false;
        }
        match &self.next_voters {
            Some(next) => has_simple_majority(next, acked),
            None => true,
        }
    }

    pub fn quorum_tick(&self, acks: &BTreeMap<NodeId, Tick>) -> Option<Tick> {
        let old_tick = majority_u64(&self.voters, acks)?;
        match &self.next_voters {
            Some(next) => Some(old_tick.min(majority_u64(next, acks)?)),
            None => Some(old_tick),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        encode_set(&mut out, &self.voters);
        match &self.next_voters {
            Some(next) => {
                out.push(1);
                encode_set(&mut out, next);
            }
            None => out.push(0),
        }
        encode_set(&mut out, &self.learners);
        encode_set(&mut out, &self.witnesses);
        out
    }

    pub fn decode(data: &[u8]) -> Option<(Self, usize)> {
        let mut pos = 0usize;
        let voters = decode_set(data, &mut pos)?;
        if pos >= data.len() {
            return None;
        }
        let has_next = data[pos];
        pos += 1;
        let next_voters = match has_next {
            0 => None,
            1 => Some(decode_set(data, &mut pos)?),
            _ => return None,
        };
        let learners = decode_set(data, &mut pos)?;
        let witnesses = decode_set(data, &mut pos)?;
        Some((
            Self {
                voters,
                next_voters,
                learners,
                witnesses,
            },
            pos,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ids: &[NodeId]) -> BTreeSet<NodeId> {
        ids.iter().copied().collect()
    }

    #[test]
    fn joint_quorum_requires_both_old_and_new_majorities() {
        let cfg = ClusterConfig {
            voters: set(&[1, 2, 3]),
            next_voters: Some(set(&[3, 4, 5])),
            learners: set(&[6]),
            witnesses: set(&[3]),
        };

        assert!(!cfg.has_quorum(&set(&[1, 2])));
        assert!(!cfg.has_quorum(&set(&[4, 5])));
        assert!(!cfg.has_quorum(&set(&[1, 2, 6])));
        assert!(cfg.has_quorum(&set(&[1, 3, 4])));
        assert!(cfg.has_quorum(&set(&[2, 3, 5])));

        let raw = cfg.encode();
        let (decoded, used) = ClusterConfig::decode(&raw).unwrap();
        assert_eq!(used, raw.len());
        assert_eq!(decoded, cfg);
    }
}
