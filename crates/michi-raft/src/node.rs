use std::collections::{BTreeMap, BTreeSet};

use michi_core::{Delivery, NodeId, Tick};
use michi_rng::Pcg32;
use michi_traits::{Consensus, ConsensusRole};

use crate::config::{ClusterConfig, ConfigChangeError};
use crate::rpc::{EntryKind, LogEntry, RaftRpc};
use crate::store::{PersistentState, RaftStore, Snapshot};

#[derive(Clone, Copy, Debug)]
pub struct RaftConfig {
    pub election_min: Tick,
    pub election_max: Tick,
    pub heartbeat_interval: Tick,
    pub lease_margin: Tick,
    pub seed: u64,
}

impl Default for RaftConfig {
    fn default() -> Self {
        Self {
            election_min: 10,
            election_max: 20,
            heartbeat_interval: 3,
            lease_margin: 2,
            seed: 42,
        }
    }
}

#[derive(Clone, Debug)]
struct ReadIndexReq {
    id: u64,
    read_index: u64,
    min_round: u64,
    acks: BTreeSet<NodeId>,
}

pub struct RaftNode<S: RaftStore> {
    id: NodeId,
    initial_config: ClusterConfig,
    config: ClusterConfig,
    cfg: RaftConfig,
    rng: Pcg32,
    store: S,
    state: PersistentState,
    role: ConsensusRole,
    leader_id: Option<NodeId>,
    leader_start_index: u64,
    commit_index: u64,
    last_applied: u64,
    applied: Vec<LogEntry>,
    election_deadline: Tick,
    heartbeat_deadline: Tick,
    votes_received: BTreeSet<NodeId>,
    next_index: BTreeMap<NodeId, u64>,
    match_index: BTreeMap<NodeId, u64>,
    heartbeat_round: u64,
    round_sent_at: BTreeMap<u64, Tick>,
    lease_acks: BTreeMap<NodeId, Tick>,
    lease_until: Tick,
    pending_reads: Vec<ReadIndexReq>,
    confirmed_reads: Vec<(u64, u64)>,
}

impl<S: RaftStore> RaftNode<S> {
    pub fn new(id: NodeId, peers: Vec<NodeId>, cfg: RaftConfig, store: S) -> Self {
        Self::new_at(id, peers, cfg, store, 0)
    }

    pub fn new_at(
        id: NodeId,
        peers: Vec<NodeId>,
        cfg: RaftConfig,
        store: S,
        now: Tick,
    ) -> Self {
        let mut voters: BTreeSet<NodeId> = peers.into_iter().collect();
        voters.insert(id);
        let initial_config = ClusterConfig::simple(voters);
        Self::new_with_config(id, initial_config, cfg, store, now)
    }

    pub fn new_with_config(
        id: NodeId,
        initial_config: ClusterConfig,
        cfg: RaftConfig,
        store: S,
        now: Tick,
    ) -> Self {
        let state = store.load();
        let rng = Pcg32::new(cfg.seed ^ id.wrapping_mul(0x9e37_79b9_7f4a_7c15), id + 1);
        let span = cfg.election_max.saturating_sub(cfg.election_min).max(1);
        let snap_idx = state.snapshot.last_included_index;

        let mut node = Self {
            id,
            initial_config: initial_config.clone(),
            config: initial_config,
            cfg,
            rng,
            store,
            state,
            role: ConsensusRole::Follower,
            leader_id: None,
            leader_start_index: 0,
            commit_index: snap_idx,
            last_applied: snap_idx,
            applied: Vec::new(),
            election_deadline: 0,
            heartbeat_deadline: now,
            votes_received: BTreeSet::new(),
            next_index: BTreeMap::new(),
            match_index: BTreeMap::new(),
            heartbeat_round: 0,
            round_sent_at: BTreeMap::new(),
            lease_acks: BTreeMap::new(),
            lease_until: 0,
            pending_reads: Vec::new(),
            confirmed_reads: Vec::new(),
        };
        node.recompute_config();
        let base_min = if node.config.is_witness(id) {
            cfg.election_min.saturating_mul(2)
        } else {
            cfg.election_min
        };
        node.election_deadline = now + base_min + node.rng.below(span);
        node
    }

    fn recompute_config(&mut self) {
        for entry in self.state.log.iter().rev() {
            if entry.kind == EntryKind::Config {
                if let Some((decoded, _)) = ClusterConfig::decode(&entry.command) {
                    self.config = decoded;
                    return;
                }
            }
        }
        if !self.state.snapshot.config.is_empty() {
            self.config = self.state.snapshot.config.clone();
        } else {
            self.config = self.initial_config.clone();
        }
    }

    fn latest_config_log_index(&self) -> Option<u64> {
        self.state
            .log
            .iter()
            .rev()
            .find(|e| e.kind == EntryKind::Config)
            .map(|e| e.index)
    }

    pub fn config(&self) -> &ClusterConfig {
        &self.config
    }

    pub fn peers(&self) -> Vec<NodeId> {
        self.config.all_peers(self.id)
    }

    pub fn leader_id(&self) -> Option<NodeId> {
        self.leader_id
    }

    pub fn voted_for(&self) -> Option<NodeId> {
        self.state.voted_for
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.state.snapshot
    }

    pub fn log_entries(&self) -> &[LogEntry] {
        &self.state.log
    }

    pub fn applied_entries(&self) -> &[LogEntry] {
        &self.applied
    }

    pub fn last_applied(&self) -> u64 {
        self.last_applied
    }

    pub fn last_log_index(&self) -> u64 {
        self.state
            .log
            .last()
            .map(|e| e.index)
            .unwrap_or(self.state.snapshot.last_included_index)
    }

    pub fn last_log_term(&self) -> u64 {
        self.state
            .log
            .last()
            .map(|e| e.term)
            .unwrap_or(self.state.snapshot.last_included_term)
    }

    pub fn term_at(&self, index: u64) -> Option<u64> {
        if index == 0 {
            return Some(0);
        }
        let base = self.state.snapshot.last_included_index;
        if index == base {
            return Some(self.state.snapshot.last_included_term);
        }
        if index < base {
            return None;
        }
        let offset = (index - base - 1) as usize;
        self.state.log.get(offset).map(|e| e.term)
    }

    pub fn entry_at(&self, index: u64) -> Option<&LogEntry> {
        let base = self.state.snapshot.last_included_index;
        if index <= base {
            return None;
        }
        let offset = (index - base - 1) as usize;
        self.state.log.get(offset)
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn into_store(self) -> S {
        self.store
    }

    pub fn match_index_of(&self, peer: NodeId) -> u64 {
        *self.match_index.get(&peer).unwrap_or(&0)
    }

    pub fn propose_config_change(
        &mut self,
        target_voters: BTreeSet<NodeId>,
        learners: BTreeSet<NodeId>,
        witnesses: BTreeSet<NodeId>,
    ) -> Result<u64, ConfigChangeError> {
        if self.role != ConsensusRole::Leader {
            return Err(ConfigChangeError::NotLeader);
        }
        if self.config.is_joint() {
            return Err(ConfigChangeError::ChangeInProgress);
        }
        if target_voters.is_empty() {
            return Err(ConfigChangeError::EmptyVoters);
        }

        let new_cfg = if target_voters == self.config.voters {
            ClusterConfig {
                voters: target_voters,
                next_voters: None,
                learners,
                witnesses,
            }
        } else {
            ClusterConfig {
                voters: self.config.voters.clone(),
                next_voters: Some(target_voters),
                learners,
                witnesses,
            }
        };

        let idx = self.append_config_entry(new_cfg);
        Ok(idx)
    }

    pub fn add_learner(&mut self, learner_id: NodeId) -> Result<u64, ConfigChangeError> {
        let mut learners = self.config.learners.clone();
        learners.insert(learner_id);
        self.propose_config_change(
            self.config.voters.clone(),
            learners,
            self.config.witnesses.clone(),
        )
    }

    pub fn promote_learner(&mut self, learner_id: NodeId) -> Result<u64, ConfigChangeError> {
        if !self.config.learners.contains(&learner_id) {
            return Err(ConfigChangeError::UnknownLearner);
        }
        let mut target_voters = self.config.voters.clone();
        target_voters.insert(learner_id);
        let mut learners = self.config.learners.clone();
        learners.remove(&learner_id);
        self.propose_config_change(target_voters, learners, self.config.witnesses.clone())
    }

    pub fn remove_voter(&mut self, voter_id: NodeId) -> Result<u64, ConfigChangeError> {
        let mut target_voters = self.config.voters.clone();
        target_voters.remove(&voter_id);
        let mut witnesses = self.config.witnesses.clone();
        witnesses.remove(&voter_id);
        self.propose_config_change(target_voters, self.config.learners.clone(), witnesses)
    }

    fn append_config_entry(&mut self, new_cfg: ClusterConfig) -> u64 {
        let index = self.last_log_index() + 1;
        let term = self.state.current_term;
        let encoded = new_cfg.encode();
        self.state.log.push(LogEntry {
            index,
            term,
            kind: EntryKind::Config,
            command: encoded,
        });
        self.recompute_config();
        for peer in self.config.all_peers(self.id) {
            self.next_index.entry(peer).or_insert(1);
            self.match_index.entry(peer).or_insert(0);
        }
        self.match_index.insert(self.id, index);
        self.persist();
        self.heartbeat_deadline = 0;
        self.advance_leader_commit();
        index
    }

    pub fn read_lease_valid(&self, now: Tick) -> Option<u64> {
        if self.role == ConsensusRole::Leader
            && self.commit_index >= self.leader_start_index
            && now < self.lease_until
        {
            Some(self.commit_index)
        } else {
            None
        }
    }

    pub fn request_read_index(&mut self, req_id: u64, now: Tick) -> Option<Vec<Delivery>> {
        if self.role != ConsensusRole::Leader || self.commit_index < self.leader_start_index {
            return None;
        }
        let read_index = self.commit_index;
        if self.config.is_single_voter(self.id) {
            self.confirmed_reads.push((req_id, read_index));
            return Some(Vec::new());
        }
        let min_round = self.heartbeat_round + 1;
        let mut acks = BTreeSet::new();
        acks.insert(self.id);
        self.pending_reads.push(ReadIndexReq {
            id: req_id,
            read_index,
            min_round,
            acks,
        });
        Some(self.broadcast_replication(now))
    }

    pub fn take_confirmed_reads(&mut self) -> Vec<(u64, u64)> {
        std::mem::take(&mut self.confirmed_reads)
    }

    pub fn compact_log(&mut self, up_to_index: u64, data: Vec<u8>) -> bool {
        if up_to_index > self.commit_index
            || up_to_index <= self.state.snapshot.last_included_index
        {
            return false;
        }
        let term = match self.term_at(up_to_index) {
            Some(t) => t,
            None => return false,
        };
        let mut snap_cfg = self.initial_config.clone();
        if !self.state.snapshot.config.is_empty() {
            snap_cfg = self.state.snapshot.config.clone();
        }
        for e in &self.state.log {
            if e.index > up_to_index {
                break;
            }
            if e.kind == EntryKind::Config {
                if let Some((decoded, _)) = ClusterConfig::decode(&e.command) {
                    snap_cfg = decoded;
                }
            }
        }
        self.state.snapshot = Snapshot {
            last_included_index: up_to_index,
            last_included_term: term,
            config: snap_cfg,
            data,
        };
        self.state.log.retain(|e| e.index > up_to_index);
        self.recompute_config();
        self.persist();
        true
    }

    fn persist(&mut self) {
        let _ = self.store.save(&self.state);
    }

    fn reset_election_deadline(&mut self, now: Tick) {
        let span = self
            .cfg
            .election_max
            .saturating_sub(self.cfg.election_min)
            .max(1);
        let base_min = if self.config.is_witness(self.id) {
            self.cfg.election_min.saturating_mul(2)
        } else {
            self.cfg.election_min
        };
        self.election_deadline = now + base_min + self.rng.below(span);
    }

    fn send_rpc(&self, to: NodeId, rpc: RaftRpc, now: Tick) -> Delivery {
        Delivery {
            from: self.id,
            to,
            at: now,
            payload: rpc.encode(),
        }
    }

    fn step_down(&mut self, new_term: u64, now: Tick) {
        self.state.current_term = new_term;
        self.state.voted_for = None;
        self.role = ConsensusRole::Follower;
        self.leader_id = None;
        self.leader_start_index = 0;
        self.votes_received.clear();
        self.pending_reads.clear();
        self.round_sent_at.clear();
        self.lease_acks.clear();
        self.lease_until = 0;
        self.reset_election_deadline(now);
        self.persist();
    }

    fn start_election(&mut self, now: Tick) -> Vec<Delivery> {
        if !self.config.is_voter(self.id) {
            self.reset_election_deadline(now);
            return Vec::new();
        }
        self.state.current_term += 1;
        self.role = ConsensusRole::Candidate;
        self.state.voted_for = Some(self.id);
        self.leader_id = None;
        self.votes_received.clear();
        self.votes_received.insert(self.id);
        self.reset_election_deadline(now);
        self.persist();

        if self.config.has_quorum(&self.votes_received) {
            return self.become_leader(now);
        }

        let rpc = RaftRpc::RequestVote {
            term: self.state.current_term,
            candidate_id: self.id,
            last_log_index: self.last_log_index(),
            last_log_term: self.last_log_term(),
        };
        self.config
            .all_voters(self.id)
            .into_iter()
            .map(|p| self.send_rpc(p, rpc.clone(), now))
            .collect()
    }

    fn become_leader(&mut self, now: Tick) -> Vec<Delivery> {
        self.role = ConsensusRole::Leader;
        self.leader_id = Some(self.id);
        self.next_index.clear();
        self.match_index.clear();
        self.lease_acks.clear();
        self.round_sent_at.clear();
        self.pending_reads.clear();

        let noop_index = self.last_log_index() + 1;
        let term = self.state.current_term;
        self.state.log.push(LogEntry {
            index: noop_index,
            term,
            kind: EntryKind::Normal,
            command: Vec::new(),
        });
        self.leader_start_index = noop_index;
        self.persist();

        for peer in self.config.all_peers(self.id) {
            self.next_index.insert(peer, noop_index);
            self.match_index.insert(peer, 0);
        }
        self.match_index.insert(self.id, noop_index);
        self.lease_acks.insert(self.id, now);
        self.lease_until = 0;
        if self.config.is_single_voter(self.id) {
            self.commit_index = noop_index;
            self.apply_committed();
            let dur = self.cfg.election_min.saturating_sub(self.cfg.lease_margin);
            self.lease_until = now + dur;
        }
        self.heartbeat_deadline = now + self.cfg.heartbeat_interval;
        self.broadcast_replication(now)
    }

    fn broadcast_replication(&mut self, now: Tick) -> Vec<Delivery> {
        self.heartbeat_deadline = now + self.cfg.heartbeat_interval;
        self.heartbeat_round += 1;
        let round = self.heartbeat_round;
        self.round_sent_at.insert(round, now);
        if self.round_sent_at.len() > 64 {
            if let Some(&oldest) = self.round_sent_at.keys().next() {
                self.round_sent_at.remove(&oldest);
            }
        }
        self.lease_acks.insert(self.id, now);
        let peers = self.config.all_peers(self.id);
        let mut out = Vec::with_capacity(peers.len());
        let snap_idx = self.state.snapshot.last_included_index;
        for peer in peers {
            let next = *self.next_index.get(&peer).unwrap_or(&1);
            if next <= snap_idx && snap_idx > 0 {
                let rpc = RaftRpc::InstallSnapshot {
                    term: self.state.current_term,
                    leader_id: self.id,
                    last_included_index: snap_idx,
                    last_included_term: self.state.snapshot.last_included_term,
                    config: self.state.snapshot.config.clone(),
                    data: self.state.snapshot.data.clone(),
                };
                out.push(self.send_rpc(peer, rpc, now));
            } else {
                let prev_index = next.saturating_sub(1);
                let prev_term = self.term_at(prev_index).unwrap_or(0);
                let entries: Vec<LogEntry> = self
                    .state
                    .log
                    .iter()
                    .filter(|e| e.index >= next)
                    .cloned()
                    .collect();
                let rpc = RaftRpc::AppendEntries {
                    term: self.state.current_term,
                    leader_id: self.id,
                    prev_log_index: prev_index,
                    prev_log_term: prev_term,
                    leader_commit: self.commit_index,
                    round,
                    entries,
                };
                out.push(self.send_rpc(peer, rpc, now));
            }
        }
        out
    }

    fn apply_committed(&mut self) {
        let base = self.state.snapshot.last_included_index;
        if self.last_applied < base {
            self.last_applied = base;
        }
        let is_witness = self.config.is_witness(self.id);
        while self.last_applied < self.commit_index {
            let next_idx = self.last_applied + 1;
            if let Some(entry) = self.entry_at(next_idx).cloned() {
                if !is_witness && entry.kind == EntryKind::Normal && !entry.command.is_empty() {
                    self.applied.push(entry);
                }
            }
            self.last_applied = next_idx;
        }
    }

    fn advance_leader_commit(&mut self) {
        let last = self.last_log_index();
        for n in ((self.commit_index + 1)..=last).rev() {
            if self.term_at(n) != Some(self.state.current_term) {
                continue;
            }
            let acked: BTreeSet<NodeId> = self
                .match_index
                .iter()
                .filter(|(_, &m)| m >= n)
                .map(|(&id, _)| id)
                .collect();
            if self.config.has_quorum(&acked) {
                self.commit_index = n;
                self.apply_committed();
                break;
            }
        }
        self.maybe_finalize_config_transition();
    }

    fn maybe_finalize_config_transition(&mut self) {
        if self.role != ConsensusRole::Leader {
            return;
        }
        let cfg_idx = match self.latest_config_log_index() {
            Some(i) if i <= self.commit_index => i,
            _ => return,
        };
        let _ = cfg_idx;

        if self.config.is_joint() {
            if let Some(target_voters) = self.config.next_voters.clone() {
                let c_new = ClusterConfig {
                    voters: target_voters,
                    next_voters: None,
                    learners: self.config.learners.clone(),
                    witnesses: self.config.witnesses.clone(),
                };
                self.append_config_entry(c_new);
            }
        } else if !self.config.is_voter(self.id) {
            self.role = ConsensusRole::Follower;
            self.leader_id = None;
            self.leader_start_index = 0;
            self.lease_until = 0;
            self.pending_reads.clear();
            self.round_sent_at.clear();
            self.lease_acks.clear();
        }
    }

    fn refresh_lease_and_reads(&mut self, from: NodeId, round: u64, now: Tick) {
        let sent_tick = match self.round_sent_at.get(&round).copied() {
            Some(t) => t,
            None => return,
        };
        let prev_self = *self.lease_acks.get(&self.id).unwrap_or(&0);
        self.lease_acks.insert(self.id, prev_self.max(now));
        let prev_peer = *self.lease_acks.get(&from).unwrap_or(&0);
        self.lease_acks.insert(from, prev_peer.max(sent_tick));

        if let Some(quorum_tick) = self.config.quorum_tick(&self.lease_acks) {
            let dur = self.cfg.election_min.saturating_sub(self.cfg.lease_margin);
            let candidate_until = quorum_tick.saturating_add(dur);
            if candidate_until > self.lease_until {
                self.lease_until = candidate_until;
            }
        }

        let mut remaining = Vec::new();
        for mut req in self.pending_reads.drain(..) {
            if round >= req.min_round {
                req.acks.insert(from);
            }
            if self.config.has_quorum(&req.acks) && self.last_applied >= req.read_index {
                self.confirmed_reads.push((req.id, req.read_index));
            } else {
                remaining.push(req);
            }
        }
        self.pending_reads = remaining;
    }

    fn handle_request_vote(
        &mut self,
        from: NodeId,
        term: u64,
        candidate_id: NodeId,
        last_log_index: u64,
        last_log_term: u64,
        now: Tick,
    ) -> Vec<Delivery> {
        if term < self.state.current_term || !self.config.is_voter(self.id) {
            return vec![self.send_rpc(
                from,
                RaftRpc::RequestVoteResp {
                    term: self.state.current_term,
                    vote_granted: false,
                },
                now,
            )];
        }
        let local_pair = (self.last_log_term(), self.last_log_index());
        let cand_pair = (last_log_term, last_log_index);
        let can_vote =
            self.state.voted_for.is_none() || self.state.voted_for == Some(candidate_id);
        let grant = can_vote && cand_pair >= local_pair;
        if grant {
            self.state.voted_for = Some(candidate_id);
            self.reset_election_deadline(now);
            self.persist();
        }
        vec![self.send_rpc(
            from,
            RaftRpc::RequestVoteResp {
                term: self.state.current_term,
                vote_granted: grant,
            },
            now,
        )]
    }

    fn handle_append_entries(
        &mut self,
        from: NodeId,
        term: u64,
        leader_id: NodeId,
        prev_log_index: u64,
        prev_log_term: u64,
        leader_commit: u64,
        round: u64,
        entries: Vec<LogEntry>,
        now: Tick,
    ) -> Vec<Delivery> {
        if term < self.state.current_term {
            return vec![self.send_rpc(
                from,
                RaftRpc::AppendEntriesResp {
                    term: self.state.current_term,
                    success: false,
                    match_index: 0,
                    conflict_index: 0,
                    round,
                },
                now,
            )];
        }

        self.role = ConsensusRole::Follower;
        self.leader_id = Some(leader_id);
        self.reset_election_deadline(now);

        let snap_idx = self.state.snapshot.last_included_index;
        if prev_log_index < snap_idx {
            let trimmed: Vec<LogEntry> = entries
                .into_iter()
                .filter(|e| e.index > snap_idx)
                .collect();
            if trimmed.is_empty() {
                return vec![self.send_rpc(
                    from,
                    RaftRpc::AppendEntriesResp {
                        term: self.state.current_term,
                        success: true,
                        match_index: snap_idx,
                        conflict_index: 0,
                        round,
                    },
                    now,
                )];
            }
            if trimmed[0].index != snap_idx + 1 {
                return vec![self.send_rpc(
                    from,
                    RaftRpc::AppendEntriesResp {
                        term: self.state.current_term,
                        success: false,
                        match_index: 0,
                        conflict_index: snap_idx + 1,
                        round,
                    },
                    now,
                )];
            }
            let mut changed = false;
            let mut matched = snap_idx;
            for e in trimmed {
                matched = e.index;
                if self.term_at(e.index) != Some(e.term) {
                    self.state.log.retain(|x| x.index < e.index);
                    self.state.log.push(e);
                    changed = true;
                }
            }
            if changed {
                self.recompute_config();
                self.persist();
            }
            if leader_commit > self.commit_index {
                self.commit_index = leader_commit.min(matched);
                self.apply_committed();
            }
            return vec![self.send_rpc(
                from,
                RaftRpc::AppendEntriesResp {
                    term: self.state.current_term,
                    success: true,
                    match_index: matched,
                    conflict_index: 0,
                    round,
                },
                now,
            )];
        }

        if self.term_at(prev_log_index) != Some(prev_log_term) {
            let conflict_index = if prev_log_index > self.last_log_index() {
                self.last_log_index() + 1
            } else {
                let bad_term = self.term_at(prev_log_index).unwrap_or(0);
                let mut first = prev_log_index;
                while first > snap_idx + 1 && self.term_at(first - 1) == Some(bad_term) {
                    first -= 1;
                }
                first
            };
            return vec![self.send_rpc(
                from,
                RaftRpc::AppendEntriesResp {
                    term: self.state.current_term,
                    success: false,
                    match_index: 0,
                    conflict_index,
                    round,
                },
                now,
            )];
        }

        let matched = prev_log_index + entries.len() as u64;
        let mut changed = false;
        for entry in entries {
            match self.term_at(entry.index) {
                Some(existing_term) if existing_term == entry.term => {}
                Some(_) => {
                    self.state.log.retain(|e| e.index < entry.index);
                    self.state.log.push(entry);
                    changed = true;
                }
                None => {
                    self.state.log.push(entry);
                    changed = true;
                }
            }
        }
        if changed {
            self.recompute_config();
            self.persist();
        }

        if leader_commit > self.commit_index {
            self.commit_index = leader_commit.min(matched);
            self.apply_committed();
        }

        vec![self.send_rpc(
            from,
            RaftRpc::AppendEntriesResp {
                term: self.state.current_term,
                success: true,
                match_index: matched,
                conflict_index: 0,
                round,
            },
            now,
        )]
    }

    fn handle_install_snapshot(
        &mut self,
        from: NodeId,
        term: u64,
        leader_id: NodeId,
        last_included_index: u64,
        last_included_term: u64,
        config: ClusterConfig,
        data: Vec<u8>,
        now: Tick,
    ) -> Vec<Delivery> {
        if term < self.state.current_term {
            return vec![self.send_rpc(
                from,
                RaftRpc::InstallSnapshotResp {
                    term: self.state.current_term,
                    last_included_index: self.state.snapshot.last_included_index,
                },
                now,
            )];
        }
        self.role = ConsensusRole::Follower;
        self.leader_id = Some(leader_id);
        self.reset_election_deadline(now);

        if last_included_index > self.state.snapshot.last_included_index {
            if self.term_at(last_included_index) == Some(last_included_term) {
                self.state.log.retain(|e| e.index > last_included_index);
            } else {
                self.state.log.clear();
            }
            self.state.snapshot = Snapshot {
                last_included_index,
                last_included_term,
                config,
                data,
            };
            if self.commit_index < last_included_index {
                self.commit_index = last_included_index;
            }
            if self.last_applied < last_included_index {
                self.last_applied = last_included_index;
            }
            self.recompute_config();
            self.persist();
        }

        vec![self.send_rpc(
            from,
            RaftRpc::InstallSnapshotResp {
                term: self.state.current_term,
                last_included_index: self.state.snapshot.last_included_index,
            },
            now,
        )]
    }
}

impl<S: RaftStore> Consensus for RaftNode<S> {
    fn node_id(&self) -> NodeId {
        self.id
    }

    fn role(&self) -> ConsensusRole {
        self.role
    }

    fn term(&self) -> u64 {
        self.state.current_term
    }

    fn commit_index(&self) -> u64 {
        self.commit_index
    }

    fn tick(&mut self, now: Tick) -> Vec<Delivery> {
        if self.config.is_learner(self.id) {
            return Vec::new();
        }
        match self.role {
            ConsensusRole::Leader => {
                if now >= self.heartbeat_deadline {
                    self.broadcast_replication(now)
                } else {
                    Vec::new()
                }
            }
            ConsensusRole::Follower | ConsensusRole::Candidate => {
                if now >= self.election_deadline {
                    self.start_election(now)
                } else {
                    Vec::new()
                }
            }
        }
    }

    fn receive(&mut self, msg: Delivery, now: Tick) -> Vec<Delivery> {
        let rpc = match RaftRpc::decode(&msg.payload) {
            Some(r) => r,
            None => return Vec::new(),
        };
        if rpc.term() > self.state.current_term {
            self.step_down(rpc.term(), now);
        }

        match rpc {
            RaftRpc::RequestVote {
                term,
                candidate_id,
                last_log_index,
                last_log_term,
            } => self.handle_request_vote(
                msg.from,
                term,
                candidate_id,
                last_log_index,
                last_log_term,
                now,
            ),
            RaftRpc::RequestVoteResp { term, vote_granted } => {
                if self.role == ConsensusRole::Candidate
                    && term == self.state.current_term
                    && vote_granted
                {
                    self.votes_received.insert(msg.from);
                    if self.config.has_quorum(&self.votes_received) {
                        return self.become_leader(now);
                    }
                }
                Vec::new()
            }
            RaftRpc::AppendEntries {
                term,
                leader_id,
                prev_log_index,
                prev_log_term,
                leader_commit,
                round,
                entries,
            } => self.handle_append_entries(
                msg.from,
                term,
                leader_id,
                prev_log_index,
                prev_log_term,
                leader_commit,
                round,
                entries,
                now,
            ),
            RaftRpc::AppendEntriesResp {
                term,
                success,
                match_index,
                conflict_index,
                round,
            } => {
                if self.role != ConsensusRole::Leader || term != self.state.current_term {
                    return Vec::new();
                }
                if success {
                    let prev_m = *self.match_index.get(&msg.from).unwrap_or(&0);
                    let new_m = prev_m.max(match_index);
                    self.match_index.insert(msg.from, new_m);
                    self.next_index.insert(msg.from, new_m + 1);
                    self.advance_leader_commit();
                } else {
                    let cur_next = *self.next_index.get(&msg.from).unwrap_or(&1);
                    let next = if conflict_index > 0 {
                        conflict_index.min(cur_next.saturating_sub(1).max(1))
                    } else {
                        cur_next.saturating_sub(1).max(1)
                    };
                    self.next_index.insert(msg.from, next.max(1));
                }
                if self.role == ConsensusRole::Leader {
                    self.refresh_lease_and_reads(msg.from, round, now);
                }
                Vec::new()
            }
            RaftRpc::InstallSnapshot {
                term,
                leader_id,
                last_included_index,
                last_included_term,
                config,
                data,
            } => self.handle_install_snapshot(
                msg.from,
                term,
                leader_id,
                last_included_index,
                last_included_term,
                config,
                data,
                now,
            ),
            RaftRpc::InstallSnapshotResp {
                term,
                last_included_index,
            } => {
                if self.role == ConsensusRole::Leader && term == self.state.current_term {
                    let prev_m = *self.match_index.get(&msg.from).unwrap_or(&0);
                    let new_m = prev_m.max(last_included_index);
                    self.match_index.insert(msg.from, new_m);
                    self.next_index.insert(msg.from, new_m + 1);
                    self.advance_leader_commit();
                }
                Vec::new()
            }
        }
    }

    fn propose(&mut self, payload: Vec<u8>) -> Option<u64> {
        if self.role != ConsensusRole::Leader {
            return None;
        }
        let index = self.last_log_index() + 1;
        let term = self.state.current_term;
        self.state.log.push(LogEntry {
            index,
            term,
            kind: EntryKind::Normal,
            command: payload,
        });
        self.persist();
        self.match_index.insert(self.id, index);
        self.heartbeat_deadline = 0;
        if self.config.is_single_voter(self.id) {
            self.commit_index = index;
            self.apply_committed();
        }
        Some(index)
    }
}
