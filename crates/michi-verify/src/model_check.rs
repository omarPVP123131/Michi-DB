use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Debug;
use std::hash::Hash;

pub trait TlaSpec {
    type State: Clone + Eq + Hash + Debug;
    type Action: Clone + Eq + Debug;

    fn init(&self) -> Vec<Self::State>;
    fn actions(&self, state: &Self::State) -> Vec<Self::Action>;
    fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State;
    fn check_invariants(&self, state: &Self::State) -> Result<(), &'static str>;
    fn independent(&self, state: &Self::State, a: &Self::Action, b: &Self::Action) -> bool;
    fn invisible(&self, action: &Self::Action) -> bool;
}

#[derive(Clone, Debug)]
pub struct ViolationTrace<A> {
    pub invariant: &'static str,
    pub actions: Vec<A>,
}

#[derive(Clone, Debug)]
pub struct ModelCheckReport<A> {
    pub states_visited: usize,
    pub transitions: usize,
    pub por_enabled: bool,
    pub violation: Option<ViolationTrace<A>>,
}

impl<A> ModelCheckReport<A> {
    pub fn is_ok(&self) -> bool {
        self.violation.is_none()
    }
}

pub fn check_spec<S: TlaSpec>(
    spec: &S,
    use_por: bool,
    max_states: usize,
) -> ModelCheckReport<S::Action> {
    let mut visited: HashSet<S::State> = HashSet::new();
    let mut parent: HashMap<S::State, Option<(S::State, S::Action)>> = HashMap::new();
    let mut queue: VecDeque<S::State> = VecDeque::new();
    let mut transitions = 0usize;

    for init_state in spec.init() {
        if let Err(inv) = spec.check_invariants(&init_state) {
            return ModelCheckReport {
                states_visited: 1,
                transitions: 0,
                por_enabled: use_por,
                violation: Some(ViolationTrace {
                    invariant: inv,
                    actions: Vec::new(),
                }),
            };
        }
        if visited.insert(init_state.clone()) {
            parent.insert(init_state.clone(), None);
            queue.push_back(init_state);
        }
    }

    while let Some(state) = queue.pop_front() {
        if visited.len() >= max_states {
            break;
        }
        let enabled = spec.actions(&state);
        if enabled.is_empty() {
            continue;
        }

        let to_explore = if use_por && enabled.len() > 1 {
            select_ample_set(spec, &state, &enabled, &visited)
        } else {
            enabled
        };

        for action in to_explore {
            transitions += 1;
            let next = spec.step(&state, &action);
            if let Err(inv) = spec.check_invariants(&next) {
                let mut trace = vec![action];
                let mut cur = state;
                while let Some(Some((prev, act))) = parent.get(&cur) {
                    trace.push(act.clone());
                    cur = prev.clone();
                }
                trace.reverse();
                return ModelCheckReport {
                    states_visited: visited.len() + 1,
                    transitions,
                    por_enabled: use_por,
                    violation: Some(ViolationTrace {
                        invariant: inv,
                        actions: trace,
                    }),
                };
            }
            if visited.insert(next.clone()) {
                parent.insert(next.clone(), Some((state.clone(), action)));
                queue.push_back(next);
                if visited.len() >= max_states {
                    break;
                }
            }
        }
    }

    ModelCheckReport {
        states_visited: visited.len(),
        transitions,
        por_enabled: use_por,
        violation: None,
    }
}

fn select_ample_set<S: TlaSpec>(
    spec: &S,
    state: &S::State,
    enabled: &[S::Action],
    visited: &HashSet<S::State>,
) -> Vec<S::Action> {
    for (i, cand) in enabled.iter().enumerate() {
        if !spec.invisible(cand) {
            continue;
        }
        let indep_all = enabled
            .iter()
            .enumerate()
            .all(|(j, other)| i == j || spec.independent(state, cand, other));
        if !indep_all {
            continue;
        }
        let next = spec.step(state, cand);
        if !visited.contains(&next) {
            return vec![cand.clone()];
        }
    }
    enabled.to_vec()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Follower,
    Candidate,
    Leader,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeState {
    pub term: u8,
    pub role: Role,
    pub voted_for: Option<u8>,
    pub votes_mask: u8,
    pub wal_flushed: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ElectionState {
    pub nodes: [NodeState; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElectionAction {
    LocalWalFlush(u8),
    StartElection(u8),
    GrantVote { from: u8, to: u8 },
    BecomeLeader(u8),
}

pub struct RaftElectionSpec {
    pub max_term: u8,
    pub max_flushes: u8,
    pub allow_double_vote: bool,
}

impl RaftElectionSpec {
    pub fn safe() -> Self {
        Self {
            max_term: 2,
            max_flushes: 2,
            allow_double_vote: false,
        }
    }

    pub fn buggy_double_vote() -> Self {
        Self {
            max_term: 2,
            max_flushes: 1,
            allow_double_vote: true,
        }
    }
}

impl TlaSpec for RaftElectionSpec {
    type State = ElectionState;
    type Action = ElectionAction;

    fn init(&self) -> Vec<Self::State> {
        let f = NodeState {
            term: 0,
            role: Role::Follower,
            voted_for: None,
            votes_mask: 0,
            wal_flushed: 0,
        };
        vec![ElectionState { nodes: [f, f, f] }]
    }

    fn actions(&self, state: &Self::State) -> Vec<Self::Action> {
        let mut out = Vec::new();
        for i in 0..3usize {
            let n = state.nodes[i];
            if n.wal_flushed < self.max_flushes {
                out.push(ElectionAction::LocalWalFlush(i as u8));
            }
            if n.term < self.max_term && n.role != Role::Leader {
                out.push(ElectionAction::StartElection(i as u8));
            }
            if n.role == Role::Candidate {
                for j in 0..3usize {
                    if i == j {
                        continue;
                    }
                    let peer = state.nodes[j];
                    let already_counted = (n.votes_mask & (1 << j)) != 0;
                    if already_counted {
                        continue;
                    }
                    let can_grant = peer.term < n.term
                        || (peer.term == n.term
                            && (peer.voted_for.is_none()
                                || peer.voted_for == Some(i as u8)
                                || self.allow_double_vote));
                    if can_grant {
                        out.push(ElectionAction::GrantVote {
                            from: j as u8,
                            to: i as u8,
                        });
                    }
                }
                if n.votes_mask.count_ones() >= 2 {
                    out.push(ElectionAction::BecomeLeader(i as u8));
                }
            }
        }
        out
    }

    fn step(&self, state: &Self::State, action: &Self::Action) -> Self::State {
        let mut next = state.clone();
        match *action {
            ElectionAction::LocalWalFlush(i) => {
                next.nodes[i as usize].wal_flushed += 1;
            }
            ElectionAction::StartElection(i) => {
                let n = &mut next.nodes[i as usize];
                n.term += 1;
                n.role = Role::Candidate;
                n.voted_for = Some(i);
                n.votes_mask = 1 << i;
            }
            ElectionAction::GrantVote { from, to } => {
                let cand_term = next.nodes[to as usize].term;
                let voter = &mut next.nodes[from as usize];
                if voter.term < cand_term {
                    voter.term = cand_term;
                    voter.role = Role::Follower;
                    voter.votes_mask = 0;
                }
                voter.voted_for = Some(to);
                next.nodes[to as usize].votes_mask |= 1 << from;
            }
            ElectionAction::BecomeLeader(i) => {
                next.nodes[i as usize].role = Role::Leader;
            }
        }
        next
    }

    fn check_invariants(&self, state: &Self::State) -> Result<(), &'static str> {
        for term in 1..=self.max_term {
            let leaders = state
                .nodes
                .iter()
                .filter(|n| n.role == Role::Leader && n.term == term)
                .count();
            if leaders > 1 {
                return Err("ElectionSafety: two leaders in the same term");
            }
        }
        Ok(())
    }

    fn independent(&self, _state: &Self::State, a: &Self::Action, b: &Self::Action) -> bool {
        match (a, b) {
            (ElectionAction::LocalWalFlush(_), _) | (_, ElectionAction::LocalWalFlush(_)) => true,
            _ => false,
        }
    }

    fn invisible(&self, action: &Self::Action) -> bool {
        matches!(action, ElectionAction::LocalWalFlush(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn por_reduces_state_space_and_preserves_election_safety() {
        let spec = RaftElectionSpec::safe();
        let full = check_spec(&spec, false, 50_000);
        let por = check_spec(&spec, true, 50_000);

        assert!(full.is_ok());
        assert!(por.is_ok());
        assert!(
            por.states_visited * 2 < full.states_visited,
            "expected POR to prune >50% of states (full={}, por={})",
            full.states_visited,
            por.states_visited
        );
    }

    #[test]
    fn mutated_spec_triggers_minimal_counterexample_under_full_and_por() {
        let buggy = RaftElectionSpec::buggy_double_vote();
        let full = check_spec(&buggy, false, 50_000);
        let por = check_spec(&buggy, true, 50_000);

        let v_full = full.violation.expect("full search must catch double vote");
        let v_por = por.violation.expect("POR search must catch double vote");
        assert_eq!(v_full.invariant, "ElectionSafety: two leaders in the same term");
        assert_eq!(v_por.invariant, "ElectionSafety: two leaders in the same term");
        assert!(!v_por.actions.is_empty());
    }
}
