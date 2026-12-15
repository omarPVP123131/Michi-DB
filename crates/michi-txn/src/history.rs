use std::collections::BTreeMap;

use michi_rng::Pcg32;
use michi_verify::{check_serializable, CommittedTxn, SerialVerdict, TxnHistory, TxnStep};

use crate::txn::{IsolationLevel, Txn, TxnManager};

const HISTORY_VERIFY_STREAM: u64 = 0x5345_5249_414c_5652;

struct ActiveSlot {
    txn: Txn,
    start_order: usize,
    steps: Vec<TxnStep>,
    ops_remaining: usize,
}

fn run_write_skew_scenario(isolation: IsolationLevel) -> TxnHistory {
    let mgr = TxnManager::in_memory_with_isolation(isolation);
    let mut initial = BTreeMap::new();
    initial.insert(b"doc_a".to_vec(), b"on".to_vec());
    initial.insert(b"doc_b".to_vec(), b"on".to_vec());

    {
        let mut init = mgr.begin();
        for (k, v) in &initial {
            init.put(k.clone(), v.clone()).unwrap();
        }
        init.commit().unwrap();
    }

    let mut t1 = mgr.begin();
    let mut t2 = mgr.begin();

    let s1 = vec![
        TxnStep::Read {
            key: b"doc_a".to_vec(),
            observed: t1.get(b"doc_a").unwrap(),
        },
        TxnStep::Read {
            key: b"doc_b".to_vec(),
            observed: t1.get(b"doc_b").unwrap(),
        },
        {
            t1.put(b"doc_a".to_vec(), b"off".to_vec()).unwrap();
            TxnStep::Write {
                key: b"doc_a".to_vec(),
                value: Some(b"off".to_vec()),
            }
        },
    ];

    let s2 = vec![
        TxnStep::Read {
            key: b"doc_a".to_vec(),
            observed: t2.get(b"doc_a").unwrap(),
        },
        TxnStep::Read {
            key: b"doc_b".to_vec(),
            observed: t2.get(b"doc_b").unwrap(),
        },
        {
            t2.put(b"doc_b".to_vec(), b"off".to_vec()).unwrap();
            TxnStep::Write {
                key: b"doc_b".to_vec(),
                value: Some(b"off".to_vec()),
            }
        },
    ];

    let id1 = t1.id();
    let id2 = t2.id();
    let mut txns = Vec::new();
    if t1.commit().is_ok() {
        txns.push(CommittedTxn {
            id: id1,
            start_order: 0,
            commit_order: 2,
            steps: s1,
        });
    }
    if t2.commit().is_ok() {
        txns.push(CommittedTxn {
            id: id2,
            start_order: 1,
            commit_order: 3,
            steps: s2,
        });
    }

    TxnHistory { initial, txns }
}

fn run_fekete_ro_scenario(isolation: IsolationLevel) -> TxnHistory {
    let mgr = TxnManager::in_memory_with_isolation(isolation);
    let mut initial = BTreeMap::new();
    initial.insert(b"x".to_vec(), b"0".to_vec());
    initial.insert(b"y".to_vec(), b"0".to_vec());

    {
        let mut init = mgr.begin();
        for (k, v) in &initial {
            init.put(k.clone(), v.clone()).unwrap();
        }
        init.commit().unwrap();
    }

    let mut t2 = mgr.begin();
    let mut t3 = mgr.begin();

    let mut s2 = vec![
        TxnStep::Read {
            key: b"x".to_vec(),
            observed: t2.get(b"x").unwrap(),
        },
        TxnStep::Read {
            key: b"y".to_vec(),
            observed: t2.get(b"y").unwrap(),
        },
    ];
    t2.put(b"y".to_vec(), b"20".to_vec()).unwrap();
    s2.push(TxnStep::Write {
        key: b"y".to_vec(),
        value: Some(b"20".to_vec()),
    });

    let mut s3 = vec![TxnStep::Read {
        key: b"x".to_vec(),
        observed: t3.get(b"x").unwrap(),
    }];
    t3.put(b"x".to_vec(), b"-11".to_vec()).unwrap();
    s3.push(TxnStep::Write {
        key: b"x".to_vec(),
        value: Some(b"-11".to_vec()),
    });

    let id2 = t2.id();
    let id3 = t3.id();
    let mut txns = Vec::new();
    if t3.commit().is_ok() {
        txns.push(CommittedTxn {
            id: id3,
            start_order: 1,
            commit_order: 2,
            steps: s3,
        });
    }

    let mut t1_ro = mgr.begin();
    let id1 = t1_ro.id();
    let s1 = vec![
        TxnStep::Read {
            key: b"x".to_vec(),
            observed: t1_ro.get(b"x").unwrap(),
        },
        TxnStep::Read {
            key: b"y".to_vec(),
            observed: t1_ro.get(b"y").unwrap(),
        },
    ];
    if t1_ro.commit().is_ok() {
        txns.push(CommittedTxn {
            id: id1,
            start_order: 3,
            commit_order: 4,
            steps: s1,
        });
    }

    if t2.commit().is_ok() {
        txns.push(CommittedTxn {
            id: id2,
            start_order: 0,
            commit_order: 5,
            steps: s2,
        });
    }

    TxnHistory { initial, txns }
}

pub fn run_random_concurrent_history(
    seed: u64,
    isolation: IsolationLevel,
    total_txns: usize,
) -> (TxnHistory, u64) {
    let mut rng = Pcg32::new(seed, HISTORY_VERIFY_STREAM);
    let mgr = TxnManager::in_memory_with_isolation(isolation);
    let num_keys = 3u64;

    let mut initial = BTreeMap::new();
    {
        let mut init = mgr.begin();
        for k in 0..num_keys {
            let key = format!("k{}", k).into_bytes();
            let val = b"0".to_vec();
            init.put(key.clone(), val.clone()).unwrap();
            initial.insert(key, val);
        }
        init.commit().unwrap();
    }

    let mut active: Vec<ActiveSlot> = Vec::new();
    let mut committed: Vec<CommittedTxn> = Vec::new();
    let mut started = 0usize;
    let mut event_clock = 0usize;
    let mut write_seq = 1u64;

    while started < total_txns || !active.is_empty() {
        let should_spawn = started < total_txns && (active.is_empty() || (active.len() < 3 && rng.below(2) == 0));
        if should_spawn {
            let txn = mgr.begin();
            let ops = 2 + (rng.below(3) as usize);
            active.push(ActiveSlot {
                txn,
                start_order: event_clock,
                steps: Vec::new(),
                ops_remaining: ops,
            });
            event_clock += 1;
            started += 1;
            continue;
        }

        let pick = rng.below(active.len() as u64) as usize;
        if active[pick].ops_remaining == 0 {
            let slot = active.swap_remove(pick);
            let id = slot.txn.id();
            let start_order = slot.start_order;
            let steps = slot.steps;
            if slot.txn.commit().is_ok() {
                committed.push(CommittedTxn {
                    id,
                    start_order,
                    commit_order: event_clock,
                    steps,
                });
            }
            event_clock += 1;
        } else {
            let slot = &mut active[pick];
            let key = format!("k{}", rng.below(num_keys)).into_bytes();
            let is_write = slot.ops_remaining == 1 && rng.below(3) != 0 || rng.below(3) == 0;
            if is_write {
                if rng.below(6) == 0 {
                    slot.txn.delete(key.clone()).unwrap();
                    slot.steps.push(TxnStep::Write { key, value: None });
                } else {
                    let val = format!("v{}", write_seq).into_bytes();
                    write_seq += 1;
                    slot.txn.put(key.clone(), val.clone()).unwrap();
                    slot.steps.push(TxnStep::Write {
                        key,
                        value: Some(val),
                    });
                }
            } else {
                let observed = slot.txn.get(&key).unwrap();
                slot.steps.push(TxnStep::Read { key, observed });
            }
            slot.ops_remaining -= 1;
            event_clock += 1;
        }
    }

    let ssi_aborts = mgr.stats().ssi_aborts;
    (
        TxnHistory {
            initial,
            txns: committed,
        },
        ssi_aborts,
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsolationContrastReport {
    pub seed: u64,
    pub cases: usize,
    pub si_violations: usize,
    pub si_min_counterexample: usize,
    pub ssi_violations: usize,
    pub ssi_aborts: u64,
    pub write_skew_si_fails: bool,
    pub write_skew_ssi_passes: bool,
    pub fekete_ro_si_fails: bool,
    pub fekete_ro_ssi_passes: bool,
}

impl IsolationContrastReport {
    pub fn is_ok(&self) -> bool {
        self.write_skew_si_fails
            && self.write_skew_ssi_passes
            && self.fekete_ro_si_fails
            && self.fekete_ro_ssi_passes
            && self.si_violations > 0
            && self.ssi_violations == 0
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} cases={} si_violations={} si_min_ce={} ssi_violations={} ssi_aborts={} write_skew(SI={},SSI={}) fekete_ro(SI={},SSI={})\n",
            self.seed,
            self.cases,
            self.si_violations,
            self.si_min_counterexample,
            self.ssi_violations,
            self.ssi_aborts,
            if self.write_skew_si_fails { "FAIL" } else { "PASS" },
            if self.write_skew_ssi_passes { "PASS" } else { "FAIL" },
            if self.fekete_ro_si_fails { "FAIL" } else { "PASS" },
            if self.fekete_ro_ssi_passes { "PASS" } else { "FAIL" },
        )
    }
}

pub fn verify_isolation_contrast(seed: u64, cases: usize) -> IsolationContrastReport {
    let write_skew_si_fails =
        !check_serializable(&run_write_skew_scenario(IsolationLevel::SnapshotIsolation))
            .is_serializable();
    let write_skew_ssi_passes =
        check_serializable(&run_write_skew_scenario(IsolationLevel::Serializable))
            .is_serializable();

    let fekete_ro_si_fails =
        !check_serializable(&run_fekete_ro_scenario(IsolationLevel::SnapshotIsolation))
            .is_serializable();
    let fekete_ro_ssi_passes =
        check_serializable(&run_fekete_ro_scenario(IsolationLevel::Serializable)).is_serializable();

    let mut rng = Pcg32::new(seed, 0x434f_4e54_5241_5354);
    let mut si_violations = 0usize;
    let mut si_min_ce = usize::MAX;
    let mut ssi_violations = 0usize;
    let mut total_ssi_aborts = 0u64;

    for _ in 0..cases {
        let case_seed = rng.next_u64();

        let (si_hist, _) =
            run_random_concurrent_history(case_seed, IsolationLevel::SnapshotIsolation, 7);
        if let SerialVerdict::NotSerializable { counterexample } = check_serializable(&si_hist) {
            si_violations += 1;
            if counterexample.len() < si_min_ce {
                si_min_ce = counterexample.len();
            }
        }

        let (ssi_hist, aborts) =
            run_random_concurrent_history(case_seed, IsolationLevel::Serializable, 7);
        total_ssi_aborts += aborts;
        if !check_serializable(&ssi_hist).is_serializable() {
            ssi_violations += 1;
        }
    }

    if si_min_ce == usize::MAX {
        si_min_ce = 0;
    }

    IsolationContrastReport {
        seed,
        cases,
        si_violations,
        si_min_counterexample: si_min_ce,
        ssi_violations,
        ssi_aborts: total_ssi_aborts,
        write_skew_si_fails,
        write_skew_ssi_passes,
        fekete_ro_si_fails,
        fekete_ro_ssi_passes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_concurrent_histories_violate_si_and_pass_ssi() {
        let report = verify_isolation_contrast(42, 80);
        assert!(report.is_ok(), "{}", report.render());
        assert!(report.si_violations > 0);
        assert_eq!(report.ssi_violations, 0);
        assert_eq!(report.si_min_counterexample, 2);
    }
}
