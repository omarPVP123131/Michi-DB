use std::collections::{BTreeMap, HashSet};

pub mod fuzz;
pub mod model_check;
pub mod observability;
pub mod properties;
pub mod serializability;

pub use fuzz::{
    fuzz_frame_parser, fuzz_synthetic_bug_target, run_fuzzer, shrink_input, BugArtifact,
    CoverageMap, FuzzReport,
};
pub use model_check::{
    check_spec, ElectionAction, ElectionState, ModelCheckReport, NodeState, RaftElectionSpec, Role,
    TlaSpec, ViolationTrace,
};
pub use observability::{render_ui_snapshot, HistogramSummary, MetricsRegistry, Span, Tracer};
pub use properties::{
    generate_history, render_history, render_verdict, run_properties, Mutant, MutantKind,
    PropertyReport, DEFAULT_CASES, HISTORY_OPS,
};
pub use serializability::{
    check_serializable, check_strict_serializable, CommittedTxn, SerialVerdict, TxnHistory,
    TxnStep,
};

pub type OpId = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Get(Vec<u8>),
    Put(Vec<u8>, Vec<u8>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Get(Option<Vec<u8>>),
    Put,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Invoke { id: OpId, op: Op },
    Return { id: OpId, reply: Reply },
}

impl Event {
    pub fn invoke(id: OpId, op: Op) -> Self {
        Event::Invoke { id, op }
    }

    pub fn respond(id: OpId, reply: Reply) -> Self {
        Event::Return { id, reply }
    }

    pub fn id(&self) -> OpId {
        match self {
            Event::Invoke { id, .. } | Event::Return { id, .. } => *id,
        }
    }
}

pub type History = Vec<Event>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryError {
    DuplicateInvoke(OpId),
    DuplicateReturn(OpId),
    ReturnWithoutInvoke(OpId),
}

pub trait Model: Clone {
    fn step(&mut self, op: &Op) -> Reply;
    fn fingerprint(&self) -> Vec<u8>;
}

#[derive(Clone, Default)]
pub struct KvModel {
    state: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl KvModel {
    pub fn new() -> Self {
        Self {
            state: BTreeMap::new(),
        }
    }

    pub fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.state.get(key).cloned()
    }

    pub fn len(&self) -> usize {
        self.state.len()
    }

    pub fn is_empty(&self) -> bool {
        self.state.is_empty()
    }
}

impl Model for KvModel {
    fn step(&mut self, op: &Op) -> Reply {
        match op {
            Op::Get(key) => Reply::Get(self.state.get(key).cloned()),
            Op::Put(key, value) => {
                self.state.insert(key.clone(), value.clone());
                Reply::Put
            }
        }
    }

    fn fingerprint(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (key, value) in &self.state {
            out.extend_from_slice(&(key.len() as u64).to_le_bytes());
            out.extend_from_slice(key);
            out.extend_from_slice(&(value.len() as u64).to_le_bytes());
            out.extend_from_slice(value);
        }
        out
    }
}

#[derive(Clone, Debug)]
struct Operation {
    id: OpId,
    call: usize,
    ret: Option<usize>,
    op: Op,
    reply: Option<Reply>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Linearizable { order: Vec<OpId> },
    Violation { counterexample: History },
    Invalid(HistoryError),
}

impl Verdict {
    pub fn is_linearizable(&self) -> bool {
        matches!(self, Verdict::Linearizable { .. })
    }
}

fn parse(history: &History) -> std::result::Result<Vec<Operation>, HistoryError> {
    let mut ops: BTreeMap<OpId, Operation> = BTreeMap::new();
    for (index, event) in history.iter().enumerate() {
        match event {
            Event::Invoke { id, op } => {
                if ops.contains_key(id) {
                    return Err(HistoryError::DuplicateInvoke(*id));
                }
                ops.insert(
                    *id,
                    Operation {
                        id: *id,
                        call: index,
                        ret: None,
                        op: op.clone(),
                        reply: None,
                    },
                );
            }
            Event::Return { id, reply } => match ops.get_mut(id) {
                None => return Err(HistoryError::ReturnWithoutInvoke(*id)),
                Some(operation) => {
                    if operation.ret.is_some() {
                        return Err(HistoryError::DuplicateReturn(*id));
                    }
                    operation.ret = Some(index);
                    operation.reply = Some(reply.clone());
                }
            },
        }
    }
    Ok(ops.into_values().collect())
}

struct Search<M: Model> {
    ops: Vec<Operation>,
    model: M,
    linearized: Vec<bool>,
    visited: HashSet<Vec<u8>>,
    order: Vec<OpId>,
}

impl<M: Model> Search<M> {
    fn new(ops: Vec<Operation>, model: M) -> Self {
        let n = ops.len();
        Self {
            ops,
            model,
            linearized: vec![false; n],
            visited: HashSet::new(),
            order: Vec::new(),
        }
    }

    fn complete(&self) -> bool {
        self.ops
            .iter()
            .enumerate()
            .all(|(i, op)| self.linearized[i] || op.reply.is_none())
    }

    fn fingerprint(&self, model: &M) -> Vec<u8> {
        let mut key = Vec::new();
        for &bit in &self.linearized {
            key.push(bit as u8);
        }
        key.extend_from_slice(&model.fingerprint());
        key
    }

    fn dfs(&mut self, model: M) -> bool {
        if self.complete() {
            return true;
        }
        if !self.visited.insert(self.fingerprint(&model)) {
            return false;
        }
        let min_ret = self
            .ops
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.linearized[*i])
            .map(|(_, op)| op.ret.unwrap_or(usize::MAX))
            .min()
            .unwrap_or(usize::MAX);

        for i in 0..self.ops.len() {
            if self.linearized[i] || self.ops[i].call >= min_ret {
                continue;
            }
            let mut next = model.clone();
            let produced = next.step(&self.ops[i].op);
            if let Some(expected) = &self.ops[i].reply {
                if *expected != produced {
                    continue;
                }
            }
            self.linearized[i] = true;
            self.order.push(self.ops[i].id);
            if self.dfs(next) {
                return true;
            }
            self.order.pop();
            self.linearized[i] = false;
        }
        false
    }

    fn run(mut self) -> Option<Vec<OpId>> {
        let initial = self.model.clone();
        if self.dfs(initial) {
            Some(self.order)
        } else {
            None
        }
    }
}

fn check_raw<M: Model>(
    history: &History,
    model: &M,
) -> std::result::Result<Option<Vec<OpId>>, HistoryError> {
    let ops = parse(history)?;
    Ok(Search::new(ops, (*model).clone()).run())
}

pub fn is_linearizable<M: Model>(history: &History, model: &M) -> bool {
    matches!(check_raw(history, model), Ok(Some(_)))
}

fn is_bad<M: Model>(history: &History, model: &M) -> bool {
    matches!(check_raw(history, model), Ok(None))
}

fn remove_op(history: &History, id: OpId) -> History {
    history.iter().filter(|e| e.id() != id).cloned().collect()
}

fn drop_return(history: &History, id: OpId) -> History {
    let mut out = Vec::with_capacity(history.len());
    for event in history {
        match event {
            Event::Return { id: rid, .. } if *rid == id => {}
            _ => out.push(event.clone()),
        }
    }
    out
}

fn minimize<M: Model>(history: &History, model: &M) -> History {
    let mut current = history.clone();

    for n in 1..=current.len() {
        let prefix: History = current[..n].to_vec();
        if is_bad(&prefix, model) {
            current.truncate(n);
            break;
        }
    }

    loop {
        let ids: Vec<OpId> = current
            .iter()
            .filter_map(|e| match e {
                Event::Invoke { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        let mut changed = false;
        for id in &ids {
            let candidate = remove_op(&current, *id);
            if candidate.len() < current.len() && is_bad(&candidate, model) {
                current = candidate;
                changed = true;
                break;
            }
        }
        if changed {
            continue;
        }
        for id in &ids {
            let candidate = drop_return(&current, *id);
            if candidate.len() < current.len() && is_bad(&candidate, model) {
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

pub fn check<M: Model>(history: &History, model: &M) -> Verdict {
    match check_raw(history, model) {
        Err(error) => Verdict::Invalid(error),
        Ok(Some(order)) => Verdict::Linearizable { order },
        Ok(None) => Verdict::Violation {
            counterexample: minimize(history, model),
        },
    }
}

pub fn check_kv(history: &History) -> Verdict {
    check(history, &KvModel::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }

    fn val(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }

    fn put(k: &str, v: &str) -> Op {
        Op::Put(key(k), val(v))
    }

    fn get(k: &str) -> Op {
        Op::Get(key(k))
    }

    fn put_ok() -> Reply {
        Reply::Put
    }

    fn got(v: Option<&str>) -> Reply {
        Reply::Get(v.map(val))
    }

    #[derive(Clone, Default)]
    struct BlindModel;

    impl Model for BlindModel {
        fn step(&mut self, op: &Op) -> Reply {
            match op {
                Op::Get(_) => Reply::Get(None),
                Op::Put(_, _) => Reply::Put,
            }
        }

        fn fingerprint(&self) -> Vec<u8> {
            Vec::new()
        }
    }

    #[test]
    fn empty_history_is_linearizable() {
        let h: History = Vec::new();
        assert!(check_kv(&h).is_linearizable());
    }

    #[test]
    fn reference_model_applies_operations_sequentially() {
        let mut model = KvModel::new();
        assert!(model.is_empty());
        assert_eq!(model.step(&put("k", "v")), put_ok());
        assert_eq!(model.get(b"k"), Some(val("v")));
        assert_eq!(model.step(&get("k")), got(Some("v")));
        assert_eq!(model.len(), 1);
    }

    #[test]
    fn sequential_put_then_get_is_linearizable() {
        let h: History = vec![
            Event::invoke(1, put("k", "v")),
            Event::respond(1, put_ok()),
            Event::invoke(2, get("k")),
            Event::respond(2, got(Some("v"))),
        ];
        assert_eq!(
            check_kv(&h),
            Verdict::Linearizable { order: vec![1, 2] }
        );
    }

    #[test]
    fn stale_read_is_a_violation() {
        let h: History = vec![
            Event::invoke(1, put("k", "v")),
            Event::respond(1, put_ok()),
            Event::invoke(2, get("k")),
            Event::respond(2, got(None)),
        ];
        match check_kv(&h) {
            Verdict::Violation { counterexample } => {
                assert!(!counterexample.is_empty());
                assert!(!is_linearizable(&counterexample, &KvModel::new()));
                assert!(counterexample.len() <= h.len());
            }
            other => panic!("expected violation, got {:?}", other),
        }
    }

    #[test]
    fn overlapping_operations_allow_reordering() {
        let h: History = vec![
            Event::invoke(1, put("a", "1")),
            Event::invoke(2, get("a")),
            Event::respond(2, got(None)),
            Event::respond(1, put_ok()),
        ];
        assert!(is_linearizable(&h, &KvModel::new()));
    }

    #[test]
    fn real_time_order_is_enforced() {
        let h: History = vec![
            Event::invoke(1, get("k")),
            Event::respond(1, got(Some("v"))),
            Event::invoke(2, put("k", "v")),
            Event::respond(2, put_ok()),
        ];
        assert!(!is_linearizable(&h, &KvModel::new()));
    }

    #[test]
    fn pending_invocation_can_be_dropped() {
        let h: History = vec![
            Event::invoke(1, put("k", "v")),
            Event::invoke(2, get("k")),
            Event::respond(2, got(None)),
        ];
        assert!(is_linearizable(&h, &KvModel::new()));
    }

    #[test]
    fn counterexample_drops_irrelevant_operations() {
        let h: History = vec![
            Event::invoke(1, put("x", "1")),
            Event::respond(1, put_ok()),
            Event::invoke(2, put("y", "2")),
            Event::respond(2, put_ok()),
            Event::invoke(3, put("z", "3")),
            Event::respond(3, put_ok()),
            Event::invoke(4, get("k")),
            Event::respond(4, got(Some("impossible"))),
        ];
        match check_kv(&h) {
            Verdict::Violation { counterexample } => {
                assert!(counterexample.len() < h.len());
                assert!(!is_linearizable(&counterexample, &KvModel::new()));
            }
            other => panic!("expected violation, got {:?}", other),
        }
    }

    #[test]
    fn overlapping_writes_allow_either_final_value() {
        let tail = |expected: Reply| -> History {
            vec![
                Event::invoke(1, put("k", "a")),
                Event::invoke(2, put("k", "b")),
                Event::respond(1, put_ok()),
                Event::respond(2, put_ok()),
                Event::invoke(3, get("k")),
                Event::respond(3, expected),
            ]
        };
        assert!(is_linearizable(&tail(got(Some("b"))), &KvModel::new()));
        assert!(is_linearizable(&tail(got(Some("a"))), &KvModel::new()));
    }

    #[test]
    fn broken_model_is_detected_by_the_checker() {
        let h: History = vec![
            Event::invoke(1, put("k", "v")),
            Event::respond(1, put_ok()),
            Event::invoke(2, get("k")),
            Event::respond(2, got(Some("v"))),
        ];
        assert!(is_linearizable(&h, &KvModel::new()));
        assert!(!is_linearizable(&h, &BlindModel));
    }

    #[test]
    fn malformed_histories_are_rejected() {
        let duplicate: History = vec![Event::invoke(1, get("k")), Event::invoke(1, put("k", "v"))];
        assert_eq!(
            check_kv(&duplicate),
            Verdict::Invalid(HistoryError::DuplicateInvoke(1))
        );

        let orphan: History = vec![Event::respond(9, put_ok())];
        assert_eq!(
            check_kv(&orphan),
            Verdict::Invalid(HistoryError::ReturnWithoutInvoke(9))
        );

        let twice: History = vec![
            Event::invoke(1, get("k")),
            Event::respond(1, got(None)),
            Event::respond(1, got(None)),
        ];
        assert_eq!(
            check_kv(&twice),
            Verdict::Invalid(HistoryError::DuplicateReturn(1))
        );
    }
}
