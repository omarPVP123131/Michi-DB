use std::collections::{BTreeMap, BTreeSet};

use michi_rng::Pcg32;
use michi_verify::{check_kv, Event, Op, Reply};

pub type ReplicaId = u8;
pub type InstanceId = (ReplicaId, u64);
pub type Ballot = (u64, ReplicaId);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EpaxosCmd {
    Put(Vec<u8>, Vec<u8>),
    Get(Vec<u8>),
    NoOp,
}

impl EpaxosCmd {
    pub fn key(&self) -> Option<&[u8]> {
        match self {
            EpaxosCmd::Put(k, _) | EpaxosCmd::Get(k) => Some(k.as_slice()),
            EpaxosCmd::NoOp => None,
        }
    }

    pub fn interferes(&self, other: &EpaxosCmd) -> bool {
        match (self.key(), other.key()) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstStatus {
    PreAccepted,
    Accepted,
    Committed,
    Executed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    pub id: InstanceId,
    pub ballot: Ballot,
    pub cmd: EpaxosCmd,
    pub seq: u64,
    pub deps: BTreeSet<InstanceId>,
    pub status: InstStatus,
}

pub struct EpaxosReplica {
    pub id: ReplicaId,
    pub alive: bool,
    next_inst: u64,
    instances: BTreeMap<InstanceId, Instance>,
    kv: BTreeMap<Vec<u8>, Vec<u8>>,
    replies: BTreeMap<InstanceId, Option<Vec<u8>>>,
    executed_order: Vec<InstanceId>,
}

impl EpaxosReplica {
    pub fn new(id: ReplicaId) -> Self {
        Self {
            id,
            alive: true,
            next_inst: 1,
            instances: BTreeMap::new(),
            kv: BTreeMap::new(),
            replies: BTreeMap::new(),
            executed_order: Vec::new(),
        }
    }

    pub fn kv_state(&self) -> &BTreeMap<Vec<u8>, Vec<u8>> {
        &self.kv
    }

    pub fn alloc_instance_id(&mut self) -> InstanceId {
        let id = (self.id, self.next_inst);
        self.next_inst += 1;
        id
    }

    pub fn local_conflicts(&self, cmd: &EpaxosCmd, exclude: InstanceId) -> (u64, BTreeSet<InstanceId>) {
        let mut max_seq = 0u64;
        let mut deps = BTreeSet::new();
        for (&iid, inst) in &self.instances {
            if iid == exclude {
                continue;
            }
            if cmd.interferes(&inst.cmd) {
                if inst.seq > max_seq {
                    max_seq = inst.seq;
                }
                deps.insert(iid);
            }
        }
        (max_seq, deps)
    }

    pub fn handle_pre_accept(
        &mut self,
        id: InstanceId,
        ballot: Ballot,
        cmd: EpaxosCmd,
        prop_seq: u64,
        prop_deps: &BTreeSet<InstanceId>,
    ) -> Option<(u64, BTreeSet<InstanceId>)> {
        if !self.alive {
            return None;
        }
        if let Some(existing) = self.instances.get(&id) {
            if existing.ballot > ballot || existing.status == InstStatus::Committed || existing.status == InstStatus::Executed {
                return None;
            }
        }
        let (local_max, local_deps) = self.local_conflicts(&cmd, id);
        let seq = prop_seq.max(local_max + 1);
        let mut deps = prop_deps.clone();
        for d in local_deps {
            deps.insert(d);
        }
        deps.remove(&id);
        self.instances.insert(
            id,
            Instance {
                id,
                ballot,
                cmd,
                seq,
                deps: deps.clone(),
                status: InstStatus::PreAccepted,
            },
        );
        Some((seq, deps))
    }

    pub fn handle_accept(
        &mut self,
        id: InstanceId,
        ballot: Ballot,
        cmd: EpaxosCmd,
        seq: u64,
        deps: &BTreeSet<InstanceId>,
    ) -> bool {
        if !self.alive {
            return false;
        }
        if let Some(existing) = self.instances.get(&id) {
            if existing.ballot > ballot {
                return false;
            }
            if existing.status == InstStatus::Committed || existing.status == InstStatus::Executed {
                return true;
            }
        }
        self.instances.insert(
            id,
            Instance {
                id,
                ballot,
                cmd,
                seq,
                deps: deps.clone(),
                status: InstStatus::Accepted,
            },
        );
        true
    }

    pub fn handle_commit(
        &mut self,
        id: InstanceId,
        ballot: Ballot,
        cmd: EpaxosCmd,
        seq: u64,
        deps: &BTreeSet<InstanceId>,
    ) {
        if !self.alive {
            return;
        }
        if let Some(existing) = self.instances.get(&id) {
            if existing.status == InstStatus::Executed {
                return;
            }
        }
        self.instances.insert(
            id,
            Instance {
                id,
                ballot,
                cmd,
                seq,
                deps: deps.clone(),
                status: InstStatus::Committed,
            },
        );
    }

    pub fn handle_prepare(&mut self, id: InstanceId, ballot: Ballot) -> Option<Option<Instance>> {
        if !self.alive {
            return None;
        }
        if let Some(inst) = self.instances.get_mut(&id) {
            if inst.ballot > ballot {
                return None;
            }
            inst.ballot = ballot;
            return Some(Some(inst.clone()));
        }
        Some(None)
    }

    pub fn execute(&mut self, target: InstanceId) -> Result<(Option<Vec<u8>>, usize), &'static str> {
        if !self.alive {
            return Err("replica down");
        }
        if let Some(inst) = self.instances.get(&target) {
            if inst.status == InstStatus::Executed {
                return Ok((self.replies.get(&target).cloned().flatten(), 0));
            }
        }

        let mut index_counter = 0usize;
        let mut indices: BTreeMap<InstanceId, usize> = BTreeMap::new();
        let mut lowlink: BTreeMap<InstanceId, usize> = BTreeMap::new();
        let mut on_stack: BTreeSet<InstanceId> = BTreeSet::new();
        let mut stack: Vec<InstanceId> = Vec::new();
        let mut sccs: Vec<Vec<InstanceId>> = Vec::new();

        self.tarjan_dfs(
            target,
            &mut index_counter,
            &mut indices,
            &mut lowlink,
            &mut on_stack,
            &mut stack,
            &mut sccs,
        )?;

        let mut cycles = 0usize;
        for mut scc in sccs {
            if scc.len() > 1 {
                cycles += 1;
            }
            scc.sort_by_key(|&iid| {
                let seq = self.instances.get(&iid).map(|i| i.seq).unwrap_or(0);
                (seq, iid.0, iid.1)
            });
            for iid in scc {
                let already = self
                    .instances
                    .get(&iid)
                    .map(|i| i.status == InstStatus::Executed)
                    .unwrap_or(true);
                if already {
                    continue;
                }
                let cmd = self.instances.get(&iid).unwrap().cmd.clone();
                let reply = match cmd {
                    EpaxosCmd::Put(k, v) => {
                        self.kv.insert(k, v);
                        None
                    }
                    EpaxosCmd::Get(k) => self.kv.get(&k).cloned(),
                    EpaxosCmd::NoOp => None,
                };
                self.replies.insert(iid, reply);
                if let Some(inst) = self.instances.get_mut(&iid) {
                    inst.status = InstStatus::Executed;
                }
                self.executed_order.push(iid);
            }
        }

        Ok((self.replies.get(&target).cloned().flatten(), cycles))
    }

    #[allow(clippy::too_many_arguments)]
    fn tarjan_dfs(
        &self,
        v: InstanceId,
        index_counter: &mut usize,
        indices: &mut BTreeMap<InstanceId, usize>,
        lowlink: &mut BTreeMap<InstanceId, usize>,
        on_stack: &mut BTreeSet<InstanceId>,
        stack: &mut Vec<InstanceId>,
        sccs: &mut Vec<Vec<InstanceId>>,
    ) -> Result<(), &'static str> {
        let inst = self
            .instances
            .get(&v)
            .ok_or("missing dependency instance")?;
        if inst.status == InstStatus::Executed {
            return Ok(());
        }
        if inst.status != InstStatus::Committed {
            return Err("uncommitted dependency");
        }

        let idx = *index_counter;
        *index_counter += 1;
        indices.insert(v, idx);
        lowlink.insert(v, idx);
        stack.push(v);
        on_stack.insert(v);

        let deps: Vec<InstanceId> = inst.deps.iter().copied().collect();
        for w in deps {
            let w_exec = self
                .instances
                .get(&w)
                .map(|i| i.status == InstStatus::Executed)
                .unwrap_or(false);
            if w_exec {
                continue;
            }
            if !indices.contains_key(&w) {
                self.tarjan_dfs(w, index_counter, indices, lowlink, on_stack, stack, sccs)?;
                let low_v = lowlink[&v];
                let low_w = lowlink[&w];
                if low_w < low_v {
                    lowlink.insert(v, low_w);
                }
            } else if on_stack.contains(&w) {
                let low_v = lowlink[&v];
                let idx_w = indices[&w];
                if idx_w < low_v {
                    lowlink.insert(v, idx_w);
                }
            }
        }

        if lowlink[&v] == indices[&v] {
            let mut scc = Vec::new();
            while let Some(w) = stack.pop() {
                on_stack.remove(&w);
                scc.push(w);
                if w == v {
                    break;
                }
            }
            sccs.push(scc);
        }
        Ok(())
    }

    pub fn execute_all_committed(&mut self) -> Result<usize, &'static str> {
        let ids: Vec<InstanceId> = self
            .instances
            .iter()
            .filter(|(_, i)| i.status == InstStatus::Committed)
            .map(|(&id, _)| id)
            .collect();
        let mut total_cycles = 0usize;
        for id in ids {
            let (_, c) = self.execute(id)?;
            total_cycles += c;
        }
        Ok(total_cycles)
    }
}

#[derive(Clone, Debug)]
pub struct ProposeOutcome {
    pub id: InstanceId,
    pub rtts: u8,
    pub seq: u64,
    pub deps_count: usize,
    pub reply: Option<Vec<u8>>,
    pub scc_cycles: usize,
}

pub struct EpaxosCluster {
    pub replicas: Vec<EpaxosReplica>,
    pub fast_commits: usize,
    pub slow_commits: usize,
    pub recoveries: usize,
    pub scc_cycles: usize,
}

impl EpaxosCluster {
    pub fn new(n: usize) -> Self {
        let replicas = (0..n).map(|i| EpaxosReplica::new(i as ReplicaId)).collect();
        Self {
            replicas,
            fast_commits: 0,
            slow_commits: 0,
            recoveries: 0,
            scc_cycles: 0,
        }
    }

    fn f(&self) -> usize {
        (self.replicas.len() - 1) / 2
    }

    fn fast_quorum_peers(&self) -> usize {
        let f = self.f();
        f + (f + 1) / 2
    }

    fn majority(&self) -> usize {
        self.replicas.len() / 2 + 1
    }

    pub fn propose(&mut self, coord: ReplicaId, cmd: EpaxosCmd) -> Result<ProposeOutcome, &'static str> {
        let c = coord as usize;
        if !self.replicas[c].alive {
            return Err("coordinator down");
        }
        let id = self.replicas[c].alloc_instance_id();
        let ballot: Ballot = (0, coord);
        let (max_seq, init_deps) = self.replicas[c].local_conflicts(&cmd, id);
        let init_seq = max_seq + 1;
        let _ = self.replicas[c].handle_pre_accept(id, ballot, cmd.clone(), init_seq, &init_deps);

        let mut same_count = 0usize;
        let mut total_ok = 1usize;
        let mut merged_seq = init_seq;
        let mut merged_deps = init_deps.clone();

        for i in 0..self.replicas.len() {
            if i == c {
                continue;
            }
            if let Some((r_seq, r_deps)) =
                self.replicas[i].handle_pre_accept(id, ballot, cmd.clone(), init_seq, &init_deps)
            {
                total_ok += 1;
                if r_seq == init_seq && r_deps == init_deps {
                    same_count += 1;
                }
                if r_seq > merged_seq {
                    merged_seq = r_seq;
                }
                for d in r_deps {
                    merged_deps.insert(d);
                }
            }
        }

        if total_ok < self.majority() {
            return Err("no quorum for PreAccept");
        }

        let rtts = if same_count >= self.fast_quorum_peers() {
            self.fast_commits += 1;
            1
        } else {
            let mut acc_ok = 0usize;
            for r in &mut self.replicas {
                if r.handle_accept(id, ballot, cmd.clone(), merged_seq, &merged_deps) {
                    acc_ok += 1;
                }
            }
            if acc_ok < self.majority() {
                return Err("no quorum for Accept");
            }
            self.slow_commits += 1;
            2
        };

        for r in &mut self.replicas {
            r.handle_commit(id, ballot, cmd.clone(), merged_seq, &merged_deps);
        }

        let (reply, cycles) = self.replicas[c].execute(id)?;
        self.scc_cycles += cycles;

        Ok(ProposeOutcome {
            id,
            rtts,
            seq: merged_seq,
            deps_count: merged_deps.len(),
            reply,
            scc_cycles: cycles,
        })
    }

    pub fn propose_concurrent_pair(
        &mut self,
        c1: ReplicaId,
        cmd1: EpaxosCmd,
        c2: ReplicaId,
        cmd2: EpaxosCmd,
    ) -> Result<(ProposeOutcome, ProposeOutcome), &'static str> {
        let i1 = c1 as usize;
        let i2 = c2 as usize;
        let id1 = self.replicas[i1].alloc_instance_id();
        let id2 = self.replicas[i2].alloc_instance_id();
        let b1: Ballot = (0, c1);
        let b2: Ballot = (0, c2);

        let (ms1, d1) = self.replicas[i1].local_conflicts(&cmd1, id1);
        let s1 = ms1 + 1;
        let (ms2, d2) = self.replicas[i2].local_conflicts(&cmd2, id2);
        let s2 = ms2 + 1;

        self.replicas[i1].handle_pre_accept(id1, b1, cmd1.clone(), s1, &d1);
        self.replicas[i2].handle_pre_accept(id2, b2, cmd2.clone(), s2, &d2);

        let mut m_seq1 = s1;
        let mut m_deps1 = d1.clone();
        let mut m_seq2 = s2;
        let mut m_deps2 = d2.clone();

        for idx in 0..self.replicas.len() {
            if idx != i1 {
                if let Some((rs, rd)) =
                    self.replicas[idx].handle_pre_accept(id1, b1, cmd1.clone(), s1, &d1)
                {
                    m_seq1 = m_seq1.max(rs);
                    for d in rd {
                        m_deps1.insert(d);
                    }
                }
            }
            if idx != i2 {
                if let Some((rs, rd)) =
                    self.replicas[idx].handle_pre_accept(id2, b2, cmd2.clone(), s2, &d2)
                {
                    m_seq2 = m_seq2.max(rs);
                    for d in rd {
                        m_deps2.insert(d);
                    }
                }
            }
        }

        let mut acc1 = 0usize;
        let mut acc2 = 0usize;
        for r in &mut self.replicas {
            if r.handle_accept(id1, b1, cmd1.clone(), m_seq1, &m_deps1) {
                acc1 += 1;
            }
            if r.handle_accept(id2, b2, cmd2.clone(), m_seq2, &m_deps2) {
                acc2 += 1;
            }
        }
        if acc1 < self.majority() || acc2 < self.majority() {
            return Err("concurrent accept lacked quorum");
        }
        self.slow_commits += 2;

        for r in &mut self.replicas {
            r.handle_commit(id1, b1, cmd1.clone(), m_seq1, &m_deps1);
            r.handle_commit(id2, b2, cmd2.clone(), m_seq2, &m_deps2);
        }

        let (rep1, cyc1) = self.replicas[i1].execute(id1)?;
        let (rep2, cyc2) = self.replicas[i2].execute(id2)?;
        self.scc_cycles += cyc1 + cyc2;

        Ok((
            ProposeOutcome {
                id: id1,
                rtts: 2,
                seq: m_seq1,
                deps_count: m_deps1.len(),
                reply: rep1,
                scc_cycles: cyc1,
            },
            ProposeOutcome {
                id: id2,
                rtts: 2,
                seq: m_seq2,
                deps_count: m_deps2.len(),
                reply: rep2,
                scc_cycles: cyc2,
            },
        ))
    }

    pub fn partial_preaccept_then_crash(
        &mut self,
        coord: ReplicaId,
        cmd: EpaxosCmd,
        reach_peers: &[ReplicaId],
    ) -> InstanceId {
        let c = coord as usize;
        let id = self.replicas[c].alloc_instance_id();
        let ballot: Ballot = (0, coord);
        let (ms, deps) = self.replicas[c].local_conflicts(&cmd, id);
        let seq = ms + 1;
        let _ = self.replicas[c].handle_pre_accept(id, ballot, cmd.clone(), seq, &deps);
        for &p in reach_peers {
            let _ = self.replicas[p as usize].handle_pre_accept(id, ballot, cmd.clone(), seq, &deps);
        }
        self.replicas[c].alive = false;
        id
    }

    pub fn explicit_prepare_recover(
        &mut self,
        recoverer: ReplicaId,
        target: InstanceId,
    ) -> Result<EpaxosCmd, &'static str> {
        let ballot: Ballot = (1, recoverer);
        let mut oks = 0usize;
        let mut found: Vec<Instance> = Vec::new();
        for r in &mut self.replicas {
            if let Some(opt_inst) = r.handle_prepare(target, ballot) {
                oks += 1;
                if let Some(inst) = opt_inst {
                    found.push(inst);
                }
            }
        }
        if oks < self.majority() {
            return Err("explicit prepare lacked majority");
        }

        if let Some(committed) = found
            .iter()
            .find(|i| i.status == InstStatus::Committed || i.status == InstStatus::Executed)
        {
            for r in &mut self.replicas {
                r.handle_commit(
                    target,
                    ballot,
                    committed.cmd.clone(),
                    committed.seq,
                    &committed.deps,
                );
            }
            self.recoveries += 1;
            return Ok(committed.cmd.clone());
        }

        let (chosen_cmd, chosen_seq, chosen_deps) = if let Some(acc) = found
            .iter()
            .filter(|i| i.status == InstStatus::Accepted)
            .max_by_key(|i| i.ballot)
        {
            (acc.cmd.clone(), acc.seq, acc.deps.clone())
        } else if !found.is_empty() {
            let mut max_seq = 0u64;
            let mut merged_deps = BTreeSet::new();
            for inst in &found {
                max_seq = max_seq.max(inst.seq);
                for &d in &inst.deps {
                    merged_deps.insert(d);
                }
            }
            (found[0].cmd.clone(), max_seq, merged_deps)
        } else {
            (EpaxosCmd::NoOp, 0, BTreeSet::new())
        };

        let mut acc_ok = 0usize;
        for r in &mut self.replicas {
            if r.handle_accept(target, ballot, chosen_cmd.clone(), chosen_seq, &chosen_deps) {
                acc_ok += 1;
            }
        }
        if acc_ok < self.majority() {
            return Err("recovery accept lacked majority");
        }
        for r in &mut self.replicas {
            r.handle_commit(target, ballot, chosen_cmd.clone(), chosen_seq, &chosen_deps);
        }
        self.recoveries += 1;
        Ok(chosen_cmd)
    }

    pub fn verify_convergence(&mut self) -> Result<bool, &'static str> {
        let mut first: Option<BTreeMap<Vec<u8>, Vec<u8>>> = None;
        for r in &mut self.replicas {
            if !r.alive {
                continue;
            }
            let c = r.execute_all_committed()?;
            self.scc_cycles += c;
            match &first {
                None => first = Some(r.kv_state().clone()),
                Some(ref_map) => {
                    if r.kv_state() != ref_map {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }
}

pub struct EpaxosReport {
    pub seed: u64,
    pub replicas: usize,
    pub fast_1rtt: usize,
    pub slow_2rtt: usize,
    pub scc_cycles: usize,
    pub recoveries: usize,
    pub replicas_converged: bool,
    pub linearizable: bool,
}

impl EpaxosReport {
    pub fn is_ok(&self) -> bool {
        self.replicas == 5
            && self.fast_1rtt >= 20
            && self.slow_2rtt >= 10
            && self.scc_cycles >= 5
            && self.recoveries == 1
            && self.replicas_converged
            && self.linearizable
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} replicas={} fast_1rtt={} slow_2rtt={} scc_cycles={} recoveries={} replicas_converged={} linearizable={}\n",
            self.seed,
            self.replicas,
            self.fast_1rtt,
            self.slow_2rtt,
            self.scc_cycles,
            self.recoveries,
            self.replicas_converged,
            self.linearizable
        )
    }
}

pub fn selftest_epaxos(seed: u64) -> Result<EpaxosReport, &'static str> {
    let mut rng = Pcg32::new(seed, 27);
    let mut cluster = EpaxosCluster::new(5);
    let mut history: Vec<Event> = Vec::new();
    let mut op_id = 1u64;

    let keys: [&[u8]; 6] = [b"k0", b"k1", b"k2", b"k3", b"k4", b"k5"];
    let vals: [&[u8]; 4] = [b"v0", b"v1", b"v2", b"v3"];

    for step in 0..30usize {
        let coord = (step % 5) as ReplicaId;
        let k = keys[(rng.next_u32() as usize) % keys.len()].to_vec();
        let is_put = (rng.next_u32() & 1) == 0 || step < 6;
        let (cmd, op) = if is_put {
            let v = vals[(rng.next_u32() as usize) % vals.len()].to_vec();
            (EpaxosCmd::Put(k.clone(), v.clone()), Op::Put(k, v))
        } else {
            (EpaxosCmd::Get(k.clone()), Op::Get(k))
        };
        let id = op_id;
        op_id += 1;
        history.push(Event::invoke(id, op));
        let out = cluster.propose(coord, cmd)?;
        let reply = if is_put {
            Reply::Put
        } else {
            Reply::Get(out.reply)
        };
        history.push(Event::respond(id, reply));
    }

    for round in 0..8usize {
        let k = keys[round % 3].to_vec();
        let v1 = format!("c1-{}", round).into_bytes();
        let v2 = format!("c2-{}", round).into_bytes();
        let c1 = (round % 5) as ReplicaId;
        let c2 = ((round + 2) % 5) as ReplicaId;

        let id1 = op_id;
        op_id += 1;
        let id2 = op_id;
        op_id += 1;
        history.push(Event::invoke(id1, Op::Put(k.clone(), v1.clone())));
        history.push(Event::invoke(id2, Op::Put(k.clone(), v2.clone())));

        let (_o1, _o2) = cluster.propose_concurrent_pair(
            c1,
            EpaxosCmd::Put(k.clone(), v1),
            c2,
            EpaxosCmd::Put(k.clone(), v2),
        )?;

        history.push(Event::respond(id1, Reply::Put));
        history.push(Event::respond(id2, Reply::Put));

        let id_get = op_id;
        op_id += 1;
        history.push(Event::invoke(id_get, Op::Get(k.clone())));
        let out_g = cluster.propose((round as ReplicaId + 1) % 5, EpaxosCmd::Get(k))?;
        history.push(Event::respond(id_get, Reply::Get(out_g.reply)));
    }

    let crashed_id = cluster.partial_preaccept_then_crash(
        0,
        EpaxosCmd::Put(b"recover-key".to_vec(), b"recovered-val".to_vec()),
        &[1, 2],
    );
    let rec_id = op_id;
    history.push(Event::invoke(
        rec_id,
        Op::Put(b"recover-key".to_vec(), b"recovered-val".to_vec()),
    ));
    let recovered_cmd = cluster.explicit_prepare_recover(1, crashed_id)?;
    if recovered_cmd == EpaxosCmd::Put(b"recover-key".to_vec(), b"recovered-val".to_vec()) {
        history.push(Event::respond(rec_id, Reply::Put));
    }

    let replicas_converged = cluster.verify_convergence()?;
    let linearizable = check_kv(&history).is_linearizable();

    Ok(EpaxosReport {
        seed,
        replicas: cluster.replicas.len(),
        fast_1rtt: cluster.fast_commits,
        slow_2rtt: cluster.slow_commits,
        scc_cycles: cluster.scc_cycles,
        recoveries: cluster.recoveries,
        replicas_converged,
        linearizable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epaxos_fast_path_1rtt_on_disjoint_keys() {
        let mut cluster = EpaxosCluster::new(5);
        for i in 0..5u8 {
            let k = format!("key-{}", i).into_bytes();
            let v = format!("val-{}", i).into_bytes();
            let out = cluster.propose(i, EpaxosCmd::Put(k, v)).unwrap();
            assert_eq!(out.rtts, 1);
        }
        assert_eq!(cluster.fast_commits, 5);
        assert_eq!(cluster.slow_commits, 0);
        assert!(cluster.verify_convergence().unwrap());
    }

    #[test]
    fn epaxos_concurrent_conflict_cycles_converge_and_linearize() {
        let report = selftest_epaxos(42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
