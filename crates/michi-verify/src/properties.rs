use std::collections::BTreeMap;

use michi_core::Digest;
use michi_rng::Pcg32;

use super::{check, is_linearizable, Event, History, KvModel, Model, Op, Reply, Verdict};

pub const HISTORY_OPS: usize = 12;
pub const DEFAULT_CASES: usize = 100;

const IMPOSSIBLE: &[u8] = b"IMPOSSIBLE";
const HISTORY_STREAM: u64 = 0x4d49_4348_495f_5645;
const PROPERTY_STREAM: u64 = 0x5052_4f50_4552_5459;

pub fn show(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn render_op(op: &Op) -> String {
    match op {
        Op::Get(key) => format!("Get({:?})", show(key)),
        Op::Put(key, value) => format!("Put({:?},{:?})", show(key), show(value)),
    }
}

pub fn render_reply(reply: &Reply) -> String {
    match reply {
        Reply::Get(None) => "Get(None)".to_string(),
        Reply::Get(Some(value)) => format!("Get(Some({:?}))", show(value)),
        Reply::Put => "Put".to_string(),
    }
}

pub fn render_history(seed: u64, history: &History) -> String {
    let mut out = format!("seed={} events={}\n", seed, history.len());
    for (index, event) in history.iter().enumerate() {
        match event {
            Event::Invoke { id, op } => {
                out.push_str(&format!("{} invoke id={} {}\n", index, id, render_op(op)))
            }
            Event::Return { id, reply } => out.push_str(&format!(
                "{} return id={} {}\n",
                index,
                id,
                render_reply(reply)
            )),
        }
    }
    out
}

pub fn render_verdict(verdict: &Verdict) -> String {
    match verdict {
        Verdict::Linearizable { order } => format!("linearizable order={:?}\n", order),
        Verdict::Violation { counterexample } => {
            format!("violation events={}\n", counterexample.len())
        }
        Verdict::Invalid(error) => format!("invalid {:?}\n", error),
    }
}

pub fn generate_history(seed: u64, ops: usize) -> History {
    if ops == 0 {
        return Vec::new();
    }
    let mut rng = Pcg32::new(seed, HISTORY_STREAM);
    let mut model = KvModel::new();
    let mut planned: Vec<(u64, Op, Reply)> = Vec::new();

    let put = Op::Put(b"k0".to_vec(), b"v1".to_vec());
    let put_reply = model.step(&put);
    planned.push((1, put, put_reply));

    if ops > 1 {
        let get = Op::Get(b"k0".to_vec());
        let get_reply = model.step(&get);
        planned.push((2, get, get_reply));
    }

    for index in planned.len()..ops {
        let key = format!("k{}", rng.below(4)).into_bytes();
        let op = if rng.below(2) == 0 {
            Op::Get(key)
        } else {
            let value = format!("v{}", rng.below(8)).into_bytes();
            Op::Put(key, value)
        };
        let reply = model.step(&op);
        planned.push((index as u64 + 1, op, reply));
    }

    let mut events: History = Vec::new();
    let mut inflight: Vec<usize> = Vec::new();
    let mut next = 0usize;
    while next < planned.len() || !inflight.is_empty() {
        let emit_return = !inflight.is_empty() && (next >= planned.len() || rng.below(2) == 0);
        if emit_return {
            let slot = rng.below(inflight.len() as u64) as usize;
            let position = inflight.swap_remove(slot);
            let (id, _, reply) = &planned[position];
            events.push(Event::respond(*id, reply.clone()));
        } else {
            let (id, op, _) = &planned[next];
            events.push(Event::invoke(*id, op.clone()));
            inflight.push(next);
            next += 1;
        }
    }

    let pending = rng.below(3) as usize;
    for _ in 0..pending {
        let id = 1 + rng.below(planned.len() as u64);
        events.retain(|event| {
            !matches!(event, Event::Return { id: rid, .. } if *rid == id)
        });
    }

    events
}

fn corrupt_one(history: &History, rng: &mut Pcg32) -> History {
    let returns: Vec<usize> = history
        .iter()
        .enumerate()
        .filter_map(|(index, event)| match event {
            Event::Return { .. } => Some(index),
            _ => None,
        })
        .collect();
    if returns.is_empty() {
        return history.clone();
    }
    let position = returns[rng.below(returns.len() as u64) as usize];
    let id = history[position].id();
    let mut out = history.clone();
    out[position] = Event::respond(id, Reply::Get(Some(IMPOSSIBLE.to_vec())));
    out
}

fn is_subsequence(small: &History, big: &History) -> bool {
    let mut matched = 0usize;
    for event in big {
        if matched < small.len() && small[matched] == *event {
            matched += 1;
        }
    }
    matched == small.len()
}

fn is_minimal_counterexample(counterexample: &History) -> bool {
    if is_linearizable(counterexample, &KvModel::new()) {
        return false;
    }
    let ids: Vec<u64> = counterexample
        .iter()
        .filter_map(|event| match event {
            Event::Invoke { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    for id in ids {
        let without_op = super::remove_op(counterexample, id);
        if without_op.len() < counterexample.len()
            && super::is_bad(&without_op, &KvModel::new())
        {
            return false;
        }
        let without_return = super::drop_return(counterexample, id);
        if without_return.len() < counterexample.len()
            && super::is_bad(&without_return, &KvModel::new())
        {
            return false;
        }
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MutantKind {
    BlindGet,
    NoWrite,
    AlwaysPresent,
    FlipValue,
}

#[derive(Clone)]
pub struct Mutant {
    kind: MutantKind,
    state: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl Mutant {
    pub fn all() -> Vec<Mutant> {
        vec![
            Mutant::new(MutantKind::BlindGet),
            Mutant::new(MutantKind::NoWrite),
            Mutant::new(MutantKind::AlwaysPresent),
            Mutant::new(MutantKind::FlipValue),
        ]
    }

    pub fn new(kind: MutantKind) -> Self {
        Self {
            kind,
            state: BTreeMap::new(),
        }
    }

    pub fn kind(&self) -> MutantKind {
        self.kind
    }

    pub fn name(&self) -> &'static str {
        match self.kind {
            MutantKind::BlindGet => "blind_get",
            MutantKind::NoWrite => "no_write",
            MutantKind::AlwaysPresent => "always_present",
            MutantKind::FlipValue => "flip_value",
        }
    }
}

impl Model for Mutant {
    fn step(&mut self, op: &Op) -> Reply {
        match (self.kind, op) {
            (MutantKind::BlindGet, Op::Get(_)) => Reply::Get(None),
            (MutantKind::AlwaysPresent, Op::Get(_)) => Reply::Get(Some(b"mutant".to_vec())),
            (MutantKind::NoWrite, Op::Put(_, _)) => Reply::Put,
            (MutantKind::FlipValue, Op::Put(key, value)) => {
                let mut altered = value.clone();
                match altered.first_mut() {
                    Some(byte) => *byte ^= 1,
                    None => altered.push(1),
                }
                self.state.insert(key.clone(), altered);
                Reply::Put
            }
            (_, Op::Get(key)) => Reply::Get(self.state.get(key).cloned()),
            (_, Op::Put(key, value)) => {
                self.state.insert(key.clone(), value.clone());
                Reply::Put
            }
        }
    }

    fn fingerprint(&self) -> Vec<u8> {
        let mut out = vec![self.kind as u8];
        for (key, value) in &self.state {
            out.extend_from_slice(&(key.len() as u64).to_le_bytes());
            out.extend_from_slice(key);
            out.extend_from_slice(&(value.len() as u64).to_le_bytes());
            out.extend_from_slice(value);
        }
        out
    }
}

pub struct PropertyReport {
    pub seed: u64,
    pub cases: usize,
    pub linearizable_accepted: usize,
    pub violations_detected: usize,
    pub counterexamples_minimal: usize,
    pub counterexamples_subsequence: usize,
    pub mutants_caught: Vec<(&'static str, bool)>,
    pub digest: u64,
}

impl PropertyReport {
    pub fn is_ok(&self) -> bool {
        self.linearizable_accepted == self.cases
            && self.violations_detected == self.cases
            && self.counterexamples_minimal == self.cases
            && self.counterexamples_subsequence == self.cases
            && self.mutants_caught.iter().all(|(_, caught)| *caught)
    }

    pub fn render(&self) -> String {
        let mut out = format!(
            "seed={} cases={} accepted={} violations={} minimal={} subsequences={} digest={:016x}\n",
            self.seed,
            self.cases,
            self.linearizable_accepted,
            self.violations_detected,
            self.counterexamples_minimal,
            self.counterexamples_subsequence,
            self.digest
        );
        for (name, caught) in &self.mutants_caught {
            out.push_str(&format!(
                "mutant {}={}\n",
                name,
                if *caught { "caught" } else { "MISSED" }
            ));
        }
        out
    }
}

pub fn run_properties(seed: u64, cases: usize) -> PropertyReport {
    let mut rng = Pcg32::new(seed, PROPERTY_STREAM);
    let mut digest = Digest::new();
    let mutants = Mutant::all();
    let mut caught = vec![false; mutants.len()];
    let mut accepted = 0usize;
    let mut violations = 0usize;
    let mut minimal = 0usize;
    let mut subsequences = 0usize;

    for _ in 0..cases {
        let case_seed = rng.next_u64();
        let history = generate_history(case_seed, HISTORY_OPS);
        let model = KvModel::new();

        let verdict = check(&history, &model);
        if verdict.is_linearizable() {
            accepted += 1;
        }

        let corrupted = corrupt_one(&history, &mut rng);
        if let Verdict::Violation { counterexample } = check(&corrupted, &model) {
            violations += 1;
            if is_minimal_counterexample(&counterexample) {
                minimal += 1;
            }
            if is_subsequence(&counterexample, &corrupted) {
                subsequences += 1;
            }
        }

        for (index, mutant) in mutants.iter().enumerate() {
            if !is_linearizable(&history, mutant) {
                caught[index] = true;
            }
        }

        digest.absorb_u64(case_seed);
        digest.absorb_bytes(render_history(case_seed, &history).as_bytes());
        digest.absorb_bytes(render_verdict(&verdict).as_bytes());
    }

    PropertyReport {
        seed,
        cases,
        linearizable_accepted: accepted,
        violations_detected: violations,
        counterexamples_minimal: minimal,
        counterexamples_subsequence: subsequences,
        mutants_caught: mutants
            .iter()
            .zip(caught)
            .map(|(mutant, caught)| (mutant.name(), caught))
            .collect(),
        digest: digest.finish(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{is_linearizable, KvModel};

    #[test]
    fn golden_history_is_stable() {
        let rendered = render_history(42, &generate_history(42, HISTORY_OPS));
        assert_eq!(rendered, include_str!("../golden/seed-42.history"));
    }

    #[test]
    fn golden_report_is_stable() {
        assert_eq!(
            run_properties(42, DEFAULT_CASES).render(),
            include_str!("../golden/seed-42.report")
        );
    }

    #[test]
    fn generated_histories_are_linearizable() {
        for seed in 0..64 {
            let history = generate_history(seed, HISTORY_OPS);
            assert!(
                is_linearizable(&history, &KvModel::new()),
                "seed {} produced a non-linearizable history",
                seed
            );
        }
    }

    #[test]
    fn property_runner_is_deterministic() {
        let a = run_properties(7, 16);
        let b = run_properties(7, 16);
        assert_eq!(a.digest, b.digest);
        assert_eq!(a.render(), b.render());
    }

    #[test]
    fn property_runner_passes_for_default_seed() {
        let report = run_properties(42, DEFAULT_CASES);
        assert!(report.is_ok(), "{}", report.render());
    }

    #[test]
    fn every_mutant_is_caught() {
        let report = run_properties(42, DEFAULT_CASES);
        for (name, caught) in &report.mutants_caught {
            assert!(*caught, "mutant {} was not caught", name);
        }
    }

    #[test]
    fn corrupted_replies_are_always_detected() {
        let report = run_properties(42, DEFAULT_CASES);
        assert_eq!(report.violations_detected, report.cases);
        assert_eq!(report.counterexamples_minimal, report.cases);
        assert_eq!(report.counterexamples_subsequence, report.cases);
    }

    #[test]
    fn histories_are_seed_reproducible() {
        assert_eq!(
            generate_history(99, HISTORY_OPS),
            generate_history(99, HISTORY_OPS)
        );
        assert_ne!(
            generate_history(99, HISTORY_OPS),
            generate_history(100, HISTORY_OPS)
        );
    }
}
