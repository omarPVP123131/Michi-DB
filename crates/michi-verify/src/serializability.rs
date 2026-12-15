use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TxnStep {
    Read {
        key: Vec<u8>,
        observed: Option<Vec<u8>>,
    },
    Write {
        key: Vec<u8>,
        value: Option<Vec<u8>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommittedTxn {
    pub id: u64,
    pub start_order: usize,
    pub commit_order: usize,
    pub steps: Vec<TxnStep>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TxnHistory {
    pub initial: BTreeMap<Vec<u8>, Vec<u8>>,
    pub txns: Vec<CommittedTxn>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SerialVerdict {
    Serializable { order: Vec<u64> },
    NotSerializable { counterexample: Vec<CommittedTxn> },
}

impl SerialVerdict {
    pub fn is_serializable(&self) -> bool {
        matches!(self, SerialVerdict::Serializable { .. })
    }
}

fn state_fingerprint(done: &[bool], state: &BTreeMap<Vec<u8>, Vec<u8>>) -> Vec<u8> {
    let mut key = Vec::with_capacity(done.len() + state.len() * 16);
    for &bit in done {
        key.push(bit as u8);
    }
    for (k, v) in state {
        key.extend_from_slice(&(k.len() as u64).to_le_bytes());
        key.extend_from_slice(k);
        key.extend_from_slice(&(v.len() as u64).to_le_bytes());
        key.extend_from_slice(v);
    }
    key
}

fn try_apply_txn(
    state: &BTreeMap<Vec<u8>, Vec<u8>>,
    txn: &CommittedTxn,
) -> Option<BTreeMap<Vec<u8>, Vec<u8>>> {
    let mut local = state.clone();
    for step in &txn.steps {
        match step {
            TxnStep::Read { key, observed } => {
                if local.get(key) != observed.as_ref() {
                    return None;
                }
            }
            TxnStep::Write { key, value } => match value {
                Some(v) => {
                    local.insert(key.clone(), v.clone());
                }
                None => {
                    local.remove(key);
                }
            },
        }
    }
    Some(local)
}

struct SerialSearch<'a> {
    txns: &'a [CommittedTxn],
    strict: bool,
    done: Vec<bool>,
    visited: HashSet<Vec<u8>>,
    order: Vec<u64>,
}

impl<'a> SerialSearch<'a> {
    fn new(txns: &'a [CommittedTxn], strict: bool) -> Self {
        Self {
            txns,
            strict,
            done: vec![false; txns.len()],
            visited: HashSet::new(),
            order: Vec::with_capacity(txns.len()),
        }
    }

    fn dfs(&mut self, remaining: usize, state: BTreeMap<Vec<u8>, Vec<u8>>) -> bool {
        if remaining == 0 {
            return true;
        }
        let fp = state_fingerprint(&self.done, &state);
        if !self.visited.insert(fp) {
            return false;
        }

        let min_commit = if self.strict {
            self.txns
                .iter()
                .enumerate()
                .filter(|(i, _)| !self.done[*i])
                .map(|(_, t)| t.commit_order)
                .min()
                .unwrap_or(usize::MAX)
        } else {
            usize::MAX
        };

        for i in 0..self.txns.len() {
            if self.done[i] {
                continue;
            }
            if self.strict && self.txns[i].start_order > min_commit {
                continue;
            }
            if let Some(next_state) = try_apply_txn(&state, &self.txns[i]) {
                self.done[i] = true;
                self.order.push(self.txns[i].id);
                if self.dfs(remaining - 1, next_state) {
                    return true;
                }
                self.order.pop();
                self.done[i] = false;
            }
        }
        false
    }

    fn run(mut self, initial: BTreeMap<Vec<u8>, Vec<u8>>) -> Option<Vec<u64>> {
        let count = self.txns.len();
        if self.dfs(count, initial) {
            Some(self.order)
        } else {
            None
        }
    }
}

fn check_raw(history: &TxnHistory, strict: bool) -> Option<Vec<u64>> {
    SerialSearch::new(&history.txns, strict).run(history.initial.clone())
}

fn all_reads_have_source(
    initial: &BTreeMap<Vec<u8>, Vec<u8>>,
    txns: &[CommittedTxn],
) -> bool {
    for txn in txns {
        let mut local_written: BTreeMap<&[u8], Option<&[u8]>> = BTreeMap::new();
        for step in &txn.steps {
            match step {
                TxnStep::Write { key, value } => {
                    local_written.insert(key.as_slice(), value.as_deref());
                }
                TxnStep::Read { key, observed } => {
                    if let Some(&local_val) = local_written.get(key.as_slice()) {
                        if local_val != observed.as_deref() {
                            return false;
                        }
                        continue;
                    }
                    let from_initial = initial.get(key).map(|v| v.as_slice()) == observed.as_deref();
                    if from_initial {
                        continue;
                    }
                    let from_other = txns.iter().any(|other| {
                        other.id != txn.id
                            && other.steps.iter().any(|s| match s {
                                TxnStep::Write { key: wk, value: wv } => {
                                    wk == key && wv.as_deref() == observed.as_deref()
                                }
                                _ => false,
                            })
                    });
                    if !from_other {
                        return false;
                    }
                }
            }
        }
    }
    true
}

fn minimize_counterexample(history: &TxnHistory, strict: bool) -> Vec<CommittedTxn> {
    let mut current = history.txns.clone();
    loop {
        let mut changed = false;
        for idx in 0..current.len() {
            let mut candidate = Vec::with_capacity(current.len() - 1);
            for (j, txn) in current.iter().enumerate() {
                if j != idx {
                    candidate.push(txn.clone());
                }
            }
            if !all_reads_have_source(&history.initial, &candidate) {
                continue;
            }
            let sub = TxnHistory {
                initial: history.initial.clone(),
                txns: candidate.clone(),
            };
            if check_raw(&sub, strict).is_none() {
                current = candidate;
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    current
}

pub fn check_serializable(history: &TxnHistory) -> SerialVerdict {
    match check_raw(history, false) {
        Some(order) => SerialVerdict::Serializable { order },
        None => SerialVerdict::NotSerializable {
            counterexample: minimize_counterexample(history, false),
        },
    }
}

pub fn check_strict_serializable(history: &TxnHistory) -> SerialVerdict {
    match check_raw(history, true) {
        Some(order) => SerialVerdict::Serializable { order },
        None => SerialVerdict::NotSerializable {
            counterexample: minimize_counterexample(history, true),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(pairs: &[(&str, &str)]) -> BTreeMap<Vec<u8>, Vec<u8>> {
        pairs
            .iter()
            .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec()))
            .collect()
    }

    fn rd(k: &str, v: Option<&str>) -> TxnStep {
        TxnStep::Read {
            key: k.as_bytes().to_vec(),
            observed: v.map(|s| s.as_bytes().to_vec()),
        }
    }

    fn wr(k: &str, v: Option<&str>) -> TxnStep {
        TxnStep::Write {
            key: k.as_bytes().to_vec(),
            value: v.map(|s| s.as_bytes().to_vec()),
        }
    }

    #[test]
    fn write_skew_is_not_serializable_and_shrinks_to_two_txns() {
        let history = TxnHistory {
            initial: kv(&[("a", "on"), ("b", "on"), ("noise", "0")]),
            txns: vec![
                CommittedTxn {
                    id: 1,
                    start_order: 0,
                    commit_order: 1,
                    steps: vec![rd("noise", Some("0")), wr("noise", Some("1"))],
                },
                CommittedTxn {
                    id: 2,
                    start_order: 2,
                    commit_order: 5,
                    steps: vec![rd("a", Some("on")), rd("b", Some("on")), wr("a", Some("off"))],
                },
                CommittedTxn {
                    id: 3,
                    start_order: 3,
                    commit_order: 6,
                    steps: vec![rd("a", Some("on")), rd("b", Some("on")), wr("b", Some("off"))],
                },
            ],
        };

        match check_serializable(&history) {
            SerialVerdict::NotSerializable { counterexample } => {
                assert_eq!(counterexample.len(), 2);
                let ids: Vec<u64> = counterexample.iter().map(|t| t.id).collect();
                assert_eq!(ids, vec![2, 3]);
            }
            other => panic!("expected NotSerializable, got {:?}", other),
        }
    }

    #[test]
    fn fekete_read_only_anomaly_is_not_serializable() {
        let history = TxnHistory {
            initial: kv(&[("x", "0"), ("y", "0")]),
            txns: vec![
                CommittedTxn {
                    id: 3,
                    start_order: 1,
                    commit_order: 2,
                    steps: vec![rd("x", Some("0")), wr("x", Some("-11"))],
                },
                CommittedTxn {
                    id: 1,
                    start_order: 3,
                    commit_order: 4,
                    steps: vec![rd("x", Some("-11")), rd("y", Some("0"))],
                },
                CommittedTxn {
                    id: 2,
                    start_order: 0,
                    commit_order: 5,
                    steps: vec![rd("x", Some("0")), rd("y", Some("0")), wr("y", Some("20"))],
                },
            ],
        };

        match check_serializable(&history) {
            SerialVerdict::NotSerializable { counterexample } => {
                assert_eq!(counterexample.len(), 3);
            }
            other => panic!("expected NotSerializable, got {:?}", other),
        }
    }

    #[test]
    fn serializable_schedule_finds_valid_order() {
        let history = TxnHistory {
            initial: kv(&[("x", "0"), ("y", "0")]),
            txns: vec![
                CommittedTxn {
                    id: 1,
                    start_order: 0,
                    commit_order: 3,
                    steps: vec![rd("x", Some("0")), wr("y", Some("1"))],
                },
                CommittedTxn {
                    id: 2,
                    start_order: 1,
                    commit_order: 2,
                    steps: vec![rd("y", Some("0")), wr("x", Some("1"))],
                },
            ],
        };
        assert!(!check_serializable(&history).is_serializable());

        let ok = TxnHistory {
            initial: kv(&[("x", "0"), ("y", "0")]),
            txns: vec![
                CommittedTxn {
                    id: 1,
                    start_order: 0,
                    commit_order: 2,
                    steps: vec![rd("x", Some("0")), wr("x", Some("1"))],
                },
                CommittedTxn {
                    id: 2,
                    start_order: 1,
                    commit_order: 3,
                    steps: vec![rd("x", Some("1")), wr("y", Some("1"))],
                },
            ],
        };
        assert_eq!(
            check_serializable(&ok),
            SerialVerdict::Serializable { order: vec![1, 2] }
        );
    }
}
