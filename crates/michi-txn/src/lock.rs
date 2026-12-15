use std::collections::{BTreeMap, BTreeSet};

use crate::mvcc::TxnId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockMode {
    Shared,
    Exclusive,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockOutcome {
    Granted,
    WouldWait { holders: Vec<TxnId> },
    Deadlock { cycle: Vec<TxnId> },
}

#[derive(Clone, Debug, Default)]
pub struct WaitForGraph {
    edges: BTreeMap<TxnId, BTreeSet<TxnId>>,
}

impl WaitForGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_edge(&mut self, waiter: TxnId, holder: TxnId) {
        if waiter == holder {
            return;
        }
        self.edges
            .entry(waiter)
            .or_insert_with(BTreeSet::new)
            .insert(holder);
    }

    pub fn remove_waiter(&mut self, waiter: TxnId) {
        self.edges.remove(&waiter);
    }

    pub fn remove_txn(&mut self, txn_id: TxnId) {
        self.edges.remove(&txn_id);
        for targets in self.edges.values_mut() {
            targets.remove(&txn_id);
        }
        self.edges.retain(|_, targets| !targets.is_empty());
    }

    pub fn find_cycle(&self) -> Option<Vec<TxnId>> {
        let mut color: BTreeMap<TxnId, u8> = BTreeMap::new();
        let mut stack: Vec<TxnId> = Vec::new();
        for &node in self.edges.keys() {
            if *color.get(&node).unwrap_or(&0) == 0 {
                if let Some(cycle) = self.dfs(node, &mut color, &mut stack) {
                    return Some(cycle);
                }
            }
        }
        None
    }

    fn dfs(
        &self,
        node: TxnId,
        color: &mut BTreeMap<TxnId, u8>,
        stack: &mut Vec<TxnId>,
    ) -> Option<Vec<TxnId>> {
        color.insert(node, 1);
        stack.push(node);
        if let Some(neighbors) = self.edges.get(&node) {
            for &next in neighbors {
                match *color.get(&next).unwrap_or(&0) {
                    1 => {
                        if let Some(pos) = stack.iter().position(|&id| id == next) {
                            return Some(stack[pos..].to_vec());
                        }
                    }
                    0 => {
                        if let Some(cycle) = self.dfs(next, color, stack) {
                            return Some(cycle);
                        }
                    }
                    _ => {}
                }
            }
        }
        stack.pop();
        color.insert(node, 2);
        None
    }

    pub fn edge_count(&self) -> usize {
        self.edges.values().map(|s| s.len()).sum()
    }
}

#[derive(Clone, Debug)]
struct LockEntry {
    mode: LockMode,
    holders: BTreeSet<TxnId>,
}

#[derive(Clone, Debug, Default)]
pub struct LockManager {
    locks: BTreeMap<Vec<u8>, LockEntry>,
    held_by: BTreeMap<TxnId, BTreeSet<Vec<u8>>>,
    wfg: WaitForGraph,
}

impl LockManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn try_acquire(&mut self, txn_id: TxnId, key: &[u8], mode: LockMode) -> LockOutcome {
        let conflicting: Vec<TxnId> = match self.locks.get(key) {
            None => Vec::new(),
            Some(entry) => match (entry.mode, mode) {
                (LockMode::Shared, LockMode::Shared) => Vec::new(),
                (LockMode::Shared, LockMode::Exclusive)
                | (LockMode::Exclusive, LockMode::Shared)
                | (LockMode::Exclusive, LockMode::Exclusive) => entry
                    .holders
                    .iter()
                    .copied()
                    .filter(|&h| h != txn_id)
                    .collect(),
            },
        };

        if conflicting.is_empty() {
            let entry = self
                .locks
                .entry(key.to_vec())
                .or_insert_with(|| LockEntry {
                    mode,
                    holders: BTreeSet::new(),
                });
            if mode == LockMode::Exclusive {
                entry.mode = LockMode::Exclusive;
            }
            entry.holders.insert(txn_id);
            self.held_by
                .entry(txn_id)
                .or_insert_with(BTreeSet::new)
                .insert(key.to_vec());
            self.wfg.remove_waiter(txn_id);
            return LockOutcome::Granted;
        }

        for &holder in &conflicting {
            self.wfg.add_edge(txn_id, holder);
        }
        if let Some(cycle) = self.wfg.find_cycle() {
            self.wfg.remove_waiter(txn_id);
            return LockOutcome::Deadlock { cycle };
        }
        LockOutcome::WouldWait {
            holders: conflicting,
        }
    }

    pub fn release_all(&mut self, txn_id: TxnId) {
        if let Some(keys) = self.held_by.remove(&txn_id) {
            for key in keys {
                let mut remove_entry = false;
                if let Some(entry) = self.locks.get_mut(&key) {
                    entry.holders.remove(&txn_id);
                    if entry.holders.is_empty() {
                        remove_entry = true;
                    }
                }
                if remove_entry {
                    self.locks.remove(&key);
                }
            }
        }
        self.wfg.remove_txn(txn_id);
    }

    pub fn select_victim(cycle: &[TxnId]) -> Option<TxnId> {
        cycle.iter().copied().max()
    }

    pub fn held_lock_count(&self) -> usize {
        self.locks.len()
    }

    pub fn wait_edges(&self) -> usize {
        self.wfg.edge_count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_locks_coexist_and_exclusive_blocks() {
        let mut lm = LockManager::new();
        assert_eq!(lm.try_acquire(1, b"k", LockMode::Shared), LockOutcome::Granted);
        assert_eq!(lm.try_acquire(2, b"k", LockMode::Shared), LockOutcome::Granted);
        assert_eq!(
            lm.try_acquire(3, b"k", LockMode::Exclusive),
            LockOutcome::WouldWait {
                holders: vec![1, 2]
            }
        );
        lm.release_all(1);
        lm.release_all(2);
        assert_eq!(
            lm.try_acquire(3, b"k", LockMode::Exclusive),
            LockOutcome::Granted
        );
    }

    #[test]
    fn two_txn_and_three_txn_deadlocks_are_detected() {
        let mut lm = LockManager::new();
        assert_eq!(lm.try_acquire(1, b"a", LockMode::Exclusive), LockOutcome::Granted);
        assert_eq!(lm.try_acquire(2, b"b", LockMode::Exclusive), LockOutcome::Granted);
        assert_eq!(
            lm.try_acquire(1, b"b", LockMode::Exclusive),
            LockOutcome::WouldWait { holders: vec![2] }
        );
        match lm.try_acquire(2, b"a", LockMode::Exclusive) {
            LockOutcome::Deadlock { cycle } => {
                assert_eq!(cycle.len(), 2);
                assert!(cycle.contains(&1) && cycle.contains(&2));
                assert_eq!(LockManager::select_victim(&cycle), Some(2));
            }
            other => panic!("expected deadlock, got {:?}", other),
        }

        let mut lm3 = LockManager::new();
        assert_eq!(lm3.try_acquire(10, b"x", LockMode::Exclusive), LockOutcome::Granted);
        assert_eq!(lm3.try_acquire(20, b"y", LockMode::Exclusive), LockOutcome::Granted);
        assert_eq!(lm3.try_acquire(30, b"z", LockMode::Exclusive), LockOutcome::Granted);
        assert!(matches!(
            lm3.try_acquire(10, b"y", LockMode::Exclusive),
            LockOutcome::WouldWait { .. }
        ));
        assert!(matches!(
            lm3.try_acquire(20, b"z", LockMode::Exclusive),
            LockOutcome::WouldWait { .. }
        ));
        match lm3.try_acquire(30, b"x", LockMode::Exclusive) {
            LockOutcome::Deadlock { cycle } => {
                assert_eq!(cycle.len(), 3);
                assert_eq!(LockManager::select_victim(&cycle), Some(30));
            }
            other => panic!("expected 3-cycle deadlock, got {:?}", other),
        }
    }
}
