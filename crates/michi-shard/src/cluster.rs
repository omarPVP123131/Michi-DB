use std::collections::BTreeMap;

use michi_core::NodeId;
use michi_rng::Pcg32;

use crate::router::{verify_range_coverage, ShardError, ShardId, Tablet};

#[derive(Clone, Copy, Debug)]
pub struct ShardConfig {
    pub nodes: usize,
    pub replication_factor: usize,
    pub split_threshold: usize,
    pub merge_threshold: usize,
}

impl Default for ShardConfig {
    fn default() -> Self {
        Self {
            nodes: 5,
            replication_factor: 3,
            split_threshold: 48,
            merge_threshold: 10,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RebalanceStats {
    pub replica_moves: usize,
    pub leader_transfers: usize,
    pub replica_imbalance: usize,
    pub leader_imbalance: usize,
}

pub struct ShardedCluster {
    cfg: ShardConfig,
    nodes: Vec<NodeId>,
    tablets: Vec<Tablet>,
    next_shard_id: ShardId,
    route_version: u64,
    splits: u64,
    merges: u64,
}

impl ShardedCluster {
    pub fn new(cfg: ShardConfig) -> Result<Self, ShardError> {
        if cfg.nodes == 0 || cfg.replication_factor == 0 || cfg.replication_factor > cfg.nodes {
            return Err(ShardError::InvalidConfig);
        }
        let nodes: Vec<NodeId> = (1..=(cfg.nodes as u64)).collect();
        let initial_replicas: Vec<NodeId> = nodes.iter().take(cfg.replication_factor).copied().collect();
        let leader = initial_replicas[0];
        let root = Tablet {
            id: 1,
            start_key: None,
            end_key: None,
            epoch: 1,
            replicas: initial_replicas,
            leader,
            data: BTreeMap::new(),
        };
        Ok(Self {
            cfg,
            nodes,
            tablets: vec![root],
            next_shard_id: 2,
            route_version: 1,
            splits: 0,
            merges: 0,
        })
    }

    pub fn route_version(&self) -> u64 {
        self.route_version
    }

    pub fn shard_count(&self) -> usize {
        self.tablets.len()
    }

    pub fn tablets(&self) -> &[Tablet] {
        &self.tablets
    }

    pub fn splits(&self) -> u64 {
        self.splits
    }

    pub fn merges(&self) -> u64 {
        self.merges
    }

    fn locate_index(&self, key: &[u8]) -> usize {
        let pos = self.tablets.partition_point(|t| match &t.start_key {
            None => true,
            Some(s) => s.as_slice() <= key,
        });
        pos.saturating_sub(1)
    }

    pub fn route(&self, key: &[u8]) -> (ShardId, u64, NodeId) {
        let t = &self.tablets[self.locate_index(key)];
        (t.id, t.epoch, t.leader)
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> Result<ShardId, ShardError> {
        let idx = self.locate_index(&key);
        let id = self.tablets[idx].id;
        self.tablets[idx].data.insert(key, value);
        if self.tablets[idx].data.len() >= self.cfg.split_threshold {
            let _ = self.split_tablet(id);
        }
        Ok(id)
    }

    pub fn put_with_epoch(
        &mut self,
        shard_id: ShardId,
        expected_epoch: u64,
        key: Vec<u8>,
        value: Vec<u8>,
    ) -> Result<(), ShardError> {
        let pos = self
            .tablets
            .iter()
            .position(|t| t.id == shard_id)
            .ok_or(ShardError::UnknownShard(shard_id))?;
        let actual_epoch = self.tablets[pos].epoch;
        if actual_epoch != expected_epoch {
            return Err(ShardError::StaleEpoch {
                expected: actual_epoch,
                got: expected_epoch,
            });
        }
        if !self.tablets[pos].contains(&key) {
            return Err(ShardError::StaleEpoch {
                expected: actual_epoch,
                got: expected_epoch,
            });
        }
        self.tablets[pos].data.insert(key, value);
        Ok(())
    }

    pub fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        let idx = self.locate_index(key);
        self.tablets[idx].data.get(key).cloned()
    }

    pub fn delete(&mut self, key: &[u8]) -> bool {
        let idx = self.locate_index(key);
        self.tablets[idx].data.remove(key).is_some()
    }

    pub fn scan(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut out = Vec::new();
        for t in &self.tablets {
            for (k, v) in &t.data {
                out.push((k.clone(), v.clone()));
            }
        }
        out
    }

    pub fn split_tablet(&mut self, shard_id: ShardId) -> Result<(ShardId, ShardId), ShardError> {
        let pos = self
            .tablets
            .iter()
            .position(|t| t.id == shard_id)
            .ok_or(ShardError::UnknownShard(shard_id))?;

        let split_key = self.tablets[pos]
            .median_key()
            .ok_or(ShardError::CannotSplit)?;

        let old = self.tablets.remove(pos);
        let mut left_data = old.data;
        let right_data = left_data.split_off(&split_key);

        let left_id = self.next_shard_id;
        let right_id = self.next_shard_id + 1;
        self.next_shard_id += 2;
        let new_epoch = old.epoch + 1;

        let left = Tablet {
            id: left_id,
            start_key: old.start_key,
            end_key: Some(split_key.clone()),
            epoch: new_epoch,
            replicas: old.replicas.clone(),
            leader: old.leader,
            data: left_data,
        };
        let right_leader = old.replicas[1 % old.replicas.len()];
        let right = Tablet {
            id: right_id,
            start_key: Some(split_key),
            end_key: old.end_key,
            epoch: new_epoch,
            replicas: old.replicas,
            leader: right_leader,
            data: right_data,
        };

        self.tablets.insert(pos, right);
        self.tablets.insert(pos, left);
        self.route_version += 1;
        self.splits += 1;
        Ok((left_id, right_id))
    }

    pub fn merge_tablets(
        &mut self,
        left_id: ShardId,
        right_id: ShardId,
    ) -> Result<ShardId, ShardError> {
        let pos = self
            .tablets
            .iter()
            .position(|t| t.id == left_id)
            .ok_or(ShardError::UnknownShard(left_id))?;
        if pos + 1 >= self.tablets.len() || self.tablets[pos + 1].id != right_id {
            return Err(ShardError::NotAdjacent);
        }

        let right = self.tablets.remove(pos + 1);
        let left = self.tablets.remove(pos);
        let merged_id = self.next_shard_id;
        self.next_shard_id += 1;

        let mut data = left.data;
        data.extend(right.data);

        let merged = Tablet {
            id: merged_id,
            start_key: left.start_key,
            end_key: right.end_key,
            epoch: left.epoch.max(right.epoch) + 1,
            replicas: left.replicas,
            leader: left.leader,
            data,
        };
        self.tablets.insert(pos, merged);
        self.route_version += 1;
        self.merges += 1;
        Ok(merged_id)
    }

    pub fn merge_underutilized(&mut self) -> usize {
        let mut merged_count = 0usize;
        let mut i = 0usize;
        while i + 1 < self.tablets.len() {
            if self.tablets[i].data.len() <= self.cfg.merge_threshold
                && self.tablets[i + 1].data.len() <= self.cfg.merge_threshold
            {
                let l = self.tablets[i].id;
                let r = self.tablets[i + 1].id;
                if self.merge_tablets(l, r).is_ok() {
                    merged_count += 1;
                    continue;
                }
            }
            i += 1;
        }
        merged_count
    }

    fn replica_loads(&self) -> BTreeMap<NodeId, usize> {
        let mut loads: BTreeMap<NodeId, usize> = self.nodes.iter().map(|&n| (n, 0)).collect();
        for t in &self.tablets {
            for &r in &t.replicas {
                *loads.entry(r).or_insert(0) += 1;
            }
        }
        loads
    }

    fn leader_loads(&self) -> BTreeMap<NodeId, usize> {
        let mut loads: BTreeMap<NodeId, usize> = self.nodes.iter().map(|&n| (n, 0)).collect();
        for t in &self.tablets {
            *loads.entry(t.leader).or_insert(0) += 1;
        }
        loads
    }

    pub fn rebalance(&mut self) -> RebalanceStats {
        let mut replica_moves = 0usize;
        let mut leader_transfers = 0usize;

        for _ in 0..256 {
            let loads = self.replica_loads();
            let (&max_node, &max_load) = loads.iter().max_by_key(|(_, &v)| v).unwrap();
            let (&min_node, &min_load) = loads.iter().min_by_key(|(_, &v)| v).unwrap();
            if max_load.saturating_sub(min_load) <= 1 {
                break;
            }
            let mut moved = false;
            for t in &mut self.tablets {
                if t.replicas.contains(&max_node) && !t.replicas.contains(&min_node) {
                    t.replicas.retain(|&r| r != max_node);
                    t.replicas.push(min_node);
                    if t.leader == max_node {
                        t.leader = t.replicas[0];
                    }
                    t.epoch += 1;
                    self.route_version += 1;
                    replica_moves += 1;
                    moved = true;
                    break;
                }
            }
            if !moved {
                break;
            }
        }

        for _ in 0..256 {
            let loads = self.leader_loads();
            let (&max_node, &max_load) = loads.iter().max_by_key(|(_, &v)| v).unwrap();
            let (&min_node, &min_load) = loads.iter().min_by_key(|(_, &v)| v).unwrap();
            if max_load.saturating_sub(min_load) <= 1 {
                break;
            }

            let mut best_direct: Option<(usize, NodeId, usize)> = None;
            for (ti, t) in self.tablets.iter().enumerate() {
                let l_load = loads[&t.leader];
                for &r in &t.replicas {
                    if r == t.leader {
                        continue;
                    }
                    let r_load = loads[&r];
                    if l_load >= r_load + 2 {
                        let gain = l_load - r_load;
                        if best_direct.map(|(_, _, g)| gain > g).unwrap_or(true) {
                            best_direct = Some((ti, r, gain));
                        }
                    }
                }
            }
            if let Some((ti, target, _)) = best_direct {
                self.tablets[ti].leader = target;
                self.tablets[ti].epoch += 1;
                self.route_version += 1;
                leader_transfers += 1;
                continue;
            }

            let mut parent: BTreeMap<NodeId, (NodeId, usize)> = BTreeMap::new();
            let mut queue = std::collections::VecDeque::new();
            queue.push_back(max_node);
            let mut found_target: Option<NodeId> = None;
            while let Some(curr) = queue.pop_front() {
                if curr == min_node || loads[&curr] + 2 <= max_load {
                    found_target = Some(curr);
                    break;
                }
                for (ti, t) in self.tablets.iter().enumerate() {
                    if t.leader == curr {
                        for &r in &t.replicas {
                            if r != max_node && !parent.contains_key(&r) {
                                parent.insert(r, (curr, ti));
                                queue.push_back(r);
                            }
                        }
                    }
                }
            }
            if let Some(mut dest) = found_target {
                while let Some(&(prev, ti)) = parent.get(&dest) {
                    self.tablets[ti].leader = dest;
                    self.tablets[ti].epoch += 1;
                    self.route_version += 1;
                    leader_transfers += 1;
                    dest = prev;
                }
            } else {
                break;
            }
        }

        let r_loads = self.replica_loads();
        let l_loads = self.leader_loads();
        let r_imbalance =
            r_loads.values().max().copied().unwrap_or(0) - r_loads.values().min().copied().unwrap_or(0);
        let l_imbalance =
            l_loads.values().max().copied().unwrap_or(0) - l_loads.values().min().copied().unwrap_or(0);

        RebalanceStats {
            replica_moves,
            leader_transfers,
            replica_imbalance: r_imbalance,
            leader_imbalance: l_imbalance,
        }
    }

    pub fn verify_invariants(&self) -> bool {
        if !verify_range_coverage(&self.tablets) {
            return false;
        }
        for t in &self.tablets {
            if t.replicas.len() != self.cfg.replication_factor {
                return false;
            }
            if !t.replicas.contains(&t.leader) {
                return false;
            }
            let mut uniq = t.replicas.clone();
            uniq.sort_unstable();
            uniq.dedup();
            if uniq.len() != t.replicas.len() {
                return false;
            }
        }
        true
    }
}

pub struct ShardSelftestReport {
    pub seed: u64,
    pub ops: usize,
    pub final_shards: usize,
    pub splits: u64,
    pub merges: u64,
    pub replica_moves: usize,
    pub leader_transfers: usize,
    pub replica_imbalance: usize,
    pub leader_imbalance: usize,
    pub stale_epoch_caught: bool,
    pub invariants_ok: bool,
    pub verified: bool,
}

impl ShardSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.verified
            && self.invariants_ok
            && self.stale_epoch_caught
            && self.splits >= 4
            && self.merges >= 1
            && self.replica_imbalance <= 1
            && self.leader_imbalance <= 1
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} ops={} shards={} splits={} merges={} replica_moves={} leader_transfers={} imbalance=({},{}) stale_epoch_caught={} invariants_ok={} verified={}\n",
            self.seed,
            self.ops,
            self.final_shards,
            self.splits,
            self.merges,
            self.replica_moves,
            self.leader_transfers,
            self.replica_imbalance,
            self.leader_imbalance,
            self.stale_epoch_caught,
            self.invariants_ok,
            self.verified
        )
    }
}

pub fn selftest_shard(seed: u64, ops: usize) -> Result<ShardSelftestReport, ShardError> {
    let mut rng = Pcg32::new(seed, 0x5348_4152_445f_5331);
    let mut cluster = ShardedCluster::new(ShardConfig {
        nodes: 5,
        replication_factor: 3,
        split_threshold: 32,
        merge_threshold: 12,
    })?;
    let mut reference: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();

    for i in 0..ops {
        let key = format!("k{:04}", rng.below(400)).into_bytes();
        if rng.below(5) == 0 {
            reference.remove(&key);
            cluster.delete(&key);
        } else {
            let val = format!("v{}-{:08x}", i, rng.next_u32()).into_bytes();
            reference.insert(key.clone(), val.clone());
            cluster.put(key, val)?;
        }
    }

    let (old_id, old_epoch, _) = cluster.route(b"k0050");
    let _ = cluster.split_tablet(old_id);
    let stale_epoch_caught = matches!(
        cluster.put_with_epoch(old_id, old_epoch, b"k0050".to_vec(), b"bad".to_vec()),
        Err(ShardError::UnknownShard(_) | ShardError::StaleEpoch { .. })
    );

    let to_delete: Vec<Vec<u8>> = reference
        .keys()
        .filter(|k| k.as_slice() >= b"k0100" && k.as_slice() < b"k0260")
        .cloned()
        .collect();
    for k in to_delete {
        reference.remove(&k);
        cluster.delete(&k);
    }
    let _ = cluster.merge_underutilized();

    let reb = cluster.rebalance();
    let invariants_ok = cluster.verify_invariants();

    let expected: Vec<(Vec<u8>, Vec<u8>)> =
        reference.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let actual = cluster.scan();
    let mut verified = actual == expected;
    for (k, v) in &reference {
        if cluster.get(k).as_ref() != Some(v) {
            verified = false;
        }
    }

    Ok(ShardSelftestReport {
        seed,
        ops,
        final_shards: cluster.shard_count(),
        splits: cluster.splits(),
        merges: cluster.merges(),
        replica_moves: reb.replica_moves,
        leader_transfers: reb.leader_transfers,
        replica_imbalance: reb.replica_imbalance,
        leader_imbalance: reb.leader_imbalance,
        stale_epoch_caught,
        invariants_ok,
        verified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_split_merge_rebalance_and_epoch_validation() {
        let report = selftest_shard(42, 1000).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }

    #[test]
    fn rebalancer_evens_twelve_tablets_across_five_nodes() {
        let mut c = ShardedCluster::new(ShardConfig {
            nodes: 5,
            replication_factor: 3,
            split_threshold: 1000,
            merge_threshold: 2,
        })
        .unwrap();
        for i in 0..240u64 {
            c.put(format!("k{:04}", i).into_bytes(), b"v".to_vec())
                .unwrap();
        }
        while c.shard_count() < 12 {
            let biggest = c
                .tablets()
                .iter()
                .max_by_key(|t| t.data.len())
                .unwrap()
                .id;
            c.split_tablet(biggest).unwrap();
        }
        let reb = c.rebalance();
        assert!(reb.replica_imbalance <= 1);
        assert!(reb.leader_imbalance <= 1);
        assert!(c.verify_invariants());
        assert_eq!(c.scan().len(), 240);
    }
}
