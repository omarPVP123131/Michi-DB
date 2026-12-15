use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use michi_rng::Pcg32;
use michi_wal::{
    decode_u64, encode_record, encode_u64, RawFile, ReplayMode, Wal, WalError, WalOp,
};

use crate::lock::{LockManager, LockMode, LockOutcome};
use crate::mvcc::{GcReport, MvccStore, TxnId, VersionValue};
use crate::tso::{Timestamp, Tso};

const TXN_WAL_KEY: &[u8] = b"__michi_txn";
const OP_PUT: u8 = 1;
const OP_DELETE: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IsolationLevel {
    SnapshotIsolation,
    Serializable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxnStatus {
    Active,
    Committed(Timestamp),
    Aborted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TxnError {
    WriteWriteConflict {
        key: Vec<u8>,
        conflict_ts: Timestamp,
    },
    SerializationFailure,
    Deadlock {
        cycle: Vec<TxnId>,
    },
    LockContention {
        holders: Vec<TxnId>,
    },
    ReadOnly,
    AlreadyFinished,
    Wal(WalError),
    CorruptedTxnRecord,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TxnStats {
    pub begun: u64,
    pub committed: u64,
    pub read_only_commits: u64,
    pub aborted: u64,
    pub conflicts: u64,
    pub ssi_aborts: u64,
    pub deadlocks: u64,
    pub replayed_txns: u64,
}

#[derive(Clone, Debug)]
struct CommittedSsiMeta {
    commit_ts: Timestamp,
    read_set: BTreeSet<Vec<u8>>,
    write_set: BTreeSet<Vec<u8>>,
    in_conflict: bool,
    out_conflict: bool,
}

fn sets_intersect(a: &BTreeSet<Vec<u8>>, b: &BTreeSet<Vec<u8>>) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (small, large) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    small.iter().any(|k| large.contains(k))
}

fn encode_txn_payload(
    txn_id: TxnId,
    commit_ts: Timestamp,
    writes: &[(Vec<u8>, VersionValue)],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&encode_u64(txn_id));
    out.extend_from_slice(&encode_u64(commit_ts));
    out.extend_from_slice(&encode_u64(writes.len() as u64));
    for (key, val) in writes {
        match val {
            VersionValue::Put(bytes) => {
                out.push(OP_PUT);
                out.extend_from_slice(&encode_u64(key.len() as u64));
                out.extend_from_slice(&encode_u64(bytes.len() as u64));
                out.extend_from_slice(key);
                out.extend_from_slice(bytes);
            }
            VersionValue::Delete => {
                out.push(OP_DELETE);
                out.extend_from_slice(&encode_u64(key.len() as u64));
                out.extend_from_slice(key);
            }
        }
    }
    out
}

fn decode_txn_payload(
    data: &[u8],
) -> Result<(TxnId, Timestamp, Vec<(Vec<u8>, VersionValue)>), TxnError> {
    let mut pos = 0usize;
    let (txn_id, u0) = decode_u64(&data[pos..]).map_err(|_| TxnError::CorruptedTxnRecord)?;
    pos += u0;
    let (commit_ts, u1) = decode_u64(&data[pos..]).map_err(|_| TxnError::CorruptedTxnRecord)?;
    pos += u1;
    let (count, u2) = decode_u64(&data[pos..]).map_err(|_| TxnError::CorruptedTxnRecord)?;
    pos += u2;

    let mut writes = Vec::with_capacity(count as usize);
    for _ in 0..count {
        if pos >= data.len() {
            return Err(TxnError::CorruptedTxnRecord);
        }
        let kind = data[pos];
        pos += 1;
        let (klen, uk) = decode_u64(&data[pos..]).map_err(|_| TxnError::CorruptedTxnRecord)?;
        pos += uk;
        let klen = klen as usize;
        match kind {
            OP_PUT => {
                let (vlen, uv) =
                    decode_u64(&data[pos..]).map_err(|_| TxnError::CorruptedTxnRecord)?;
                pos += uv;
                let vlen = vlen as usize;
                if pos + klen + vlen > data.len() {
                    return Err(TxnError::CorruptedTxnRecord);
                }
                let key = data[pos..pos + klen].to_vec();
                pos += klen;
                let val = data[pos..pos + vlen].to_vec();
                pos += vlen;
                writes.push((key, VersionValue::Put(val)));
            }
            OP_DELETE => {
                if pos + klen > data.len() {
                    return Err(TxnError::CorruptedTxnRecord);
                }
                let key = data[pos..pos + klen].to_vec();
                pos += klen;
                writes.push((key, VersionValue::Delete));
            }
            _ => return Err(TxnError::CorruptedTxnRecord),
        }
    }
    if pos != data.len() {
        return Err(TxnError::CorruptedTxnRecord);
    }
    Ok((txn_id, commit_ts, writes))
}

struct StoreState {
    mvcc: MvccStore,
    wal: Option<Wal>,
    active: BTreeMap<TxnId, Timestamp>,
    locks: LockManager,
    committed_ssi: Vec<CommittedSsiMeta>,
    stats: TxnStats,
}

struct ManagerInner {
    tso: Tso,
    next_txn_id: AtomicU64,
    isolation: IsolationLevel,
    state: Mutex<StoreState>,
}

pub struct TxnManager {
    inner: Arc<ManagerInner>,
}

impl Clone for TxnManager {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl TxnManager {
    pub fn in_memory() -> Self {
        Self::in_memory_with_isolation(IsolationLevel::SnapshotIsolation)
    }

    pub fn in_memory_with_isolation(isolation: IsolationLevel) -> Self {
        Self {
            inner: Arc::new(ManagerInner {
                tso: Tso::new(1),
                next_txn_id: AtomicU64::new(1),
                isolation,
                state: Mutex::new(StoreState {
                    mvcc: MvccStore::new(),
                    wal: None,
                    active: BTreeMap::new(),
                    locks: LockManager::new(),
                    committed_ssi: Vec::new(),
                    stats: TxnStats::default(),
                }),
            }),
        }
    }

    pub fn open(wal_path: &[u8]) -> Result<Self, TxnError> {
        Self::open_with_isolation(wal_path, IsolationLevel::SnapshotIsolation)
    }

    pub fn open_with_isolation(
        wal_path: &[u8],
        isolation: IsolationLevel,
    ) -> Result<Self, TxnError> {
        let (wal, replay) =
            Wal::open(wal_path, ReplayMode::TruncateTail).map_err(TxnError::Wal)?;
        let mut mvcc = MvccStore::new();
        let mut max_txn_id = 0u64;
        let mut max_commit_ts = 0u64;
        let mut replayed_txns = 0u64;

        for record in replay.records {
            if let WalOp::Put { key, value } = record.op {
                if key.as_slice() == TXN_WAL_KEY {
                    let (txn_id, commit_ts, writes) = decode_txn_payload(&value)?;
                    if txn_id > max_txn_id {
                        max_txn_id = txn_id;
                    }
                    if commit_ts > max_commit_ts {
                        max_commit_ts = commit_ts;
                    }
                    mvcc.apply_commit(txn_id, commit_ts, &writes);
                    replayed_txns += 1;
                }
            }
        }

        let tso = Tso::new(max_commit_ts.saturating_add(1));
        let mut stats = TxnStats::default();
        stats.replayed_txns = replayed_txns;

        Ok(Self {
            inner: Arc::new(ManagerInner {
                tso,
                next_txn_id: AtomicU64::new(max_txn_id.saturating_add(1)),
                isolation,
                state: Mutex::new(StoreState {
                    mvcc,
                    wal: Some(wal),
                    active: BTreeMap::new(),
                    locks: LockManager::new(),
                    committed_ssi: Vec::new(),
                    stats,
                }),
            }),
        })
    }

    pub fn begin(&self) -> Txn {
        let txn_id = self.inner.next_txn_id.fetch_add(1, Ordering::SeqCst);
        let mut guard = self.inner.state.lock().unwrap();
        let start_ts = self.inner.tso.next();
        guard.active.insert(txn_id, start_ts);
        guard.stats.begun += 1;
        drop(guard);

        Txn {
            inner: Arc::clone(&self.inner),
            id: txn_id,
            start_ts,
            read_only: false,
            read_set: BTreeSet::new(),
            write_set: BTreeMap::new(),
            status: TxnStatus::Active,
        }
    }

    pub fn begin_as_of(&self, as_of_ts: Timestamp) -> Txn {
        let txn_id = self.inner.next_txn_id.fetch_add(1, Ordering::SeqCst);
        let mut guard = self.inner.state.lock().unwrap();
        guard.active.insert(txn_id, as_of_ts);
        guard.stats.begun += 1;
        drop(guard);

        Txn {
            inner: Arc::clone(&self.inner),
            id: txn_id,
            start_ts: as_of_ts,
            read_only: true,
            read_set: BTreeSet::new(),
            write_set: BTreeMap::new(),
            status: TxnStatus::Active,
        }
    }

    pub fn read_as_of(&self, key: &[u8], as_of_ts: Timestamp) -> Option<Vec<u8>> {
        self.inner.state.lock().unwrap().mvcc.read(key, as_of_ts)
    }

    pub fn scan_as_of(&self, as_of_ts: Timestamp) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.inner.state.lock().unwrap().mvcc.scan(as_of_ts)
    }

    pub fn range_as_of(
        &self,
        start: &[u8],
        end: &[u8],
        as_of_ts: Timestamp,
    ) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.inner
            .state
            .lock()
            .unwrap()
            .mvcc
            .range(start, end, as_of_ts)
    }

    pub fn gc(&self) -> GcReport {
        let mut guard = self.inner.state.lock().unwrap();
        let watermark = guard
            .active
            .values()
            .copied()
            .min()
            .unwrap_or_else(|| self.inner.tso.current());
        let report = guard.mvcc.gc(watermark);
        guard.committed_ssi.retain(|m| m.commit_ts >= watermark);
        report
    }

    pub fn gc_before(&self, requested_ts: Timestamp) -> GcReport {
        let mut guard = self.inner.state.lock().unwrap();
        let safe = match guard.active.values().copied().min() {
            Some(min_active) => requested_ts.min(min_active),
            None => requested_ts,
        };
        let report = guard.mvcc.gc(safe);
        guard.committed_ssi.retain(|m| m.commit_ts >= safe);
        report
    }

    pub fn isolation(&self) -> IsolationLevel {
        self.inner.isolation
    }

    pub fn stats(&self) -> TxnStats {
        self.inner.state.lock().unwrap().stats
    }

    pub fn active_count(&self) -> usize {
        self.inner.state.lock().unwrap().active.len()
    }

    pub fn min_active_ts(&self) -> Option<Timestamp> {
        self.inner
            .state
            .lock()
            .unwrap()
            .active
            .values()
            .copied()
            .min()
    }

    pub fn version_count(&self) -> usize {
        self.inner.state.lock().unwrap().mvcc.version_count()
    }

    pub fn current_ts(&self) -> Timestamp {
        self.inner.tso.current()
    }
}

pub struct Txn {
    inner: Arc<ManagerInner>,
    id: TxnId,
    start_ts: Timestamp,
    read_only: bool,
    read_set: BTreeSet<Vec<u8>>,
    write_set: BTreeMap<Vec<u8>, VersionValue>,
    status: TxnStatus,
}

impl Txn {
    pub fn id(&self) -> TxnId {
        self.id
    }

    pub fn start_ts(&self) -> Timestamp {
        self.start_ts
    }

    pub fn status(&self) -> TxnStatus {
        self.status
    }

    pub fn acquire_lock(&mut self, key: &[u8], mode: LockMode) -> Result<(), TxnError> {
        if self.status != TxnStatus::Active {
            return Err(TxnError::AlreadyFinished);
        }
        if self.read_only && mode == LockMode::Exclusive {
            return Err(TxnError::ReadOnly);
        }
        let mut guard = self.inner.state.lock().unwrap();
        match guard.locks.try_acquire(self.id, key, mode) {
            LockOutcome::Granted => Ok(()),
            LockOutcome::WouldWait { holders } => Err(TxnError::LockContention { holders }),
            LockOutcome::Deadlock { cycle } => {
                guard.stats.deadlocks += 1;
                Err(TxnError::Deadlock { cycle })
            }
        }
    }

    pub fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, TxnError> {
        if self.status != TxnStatus::Active {
            return Err(TxnError::AlreadyFinished);
        }
        self.read_set.insert(key.to_vec());
        if let Some(buffered) = self.write_set.get(key) {
            return Ok(match buffered {
                VersionValue::Put(v) => Some(v.clone()),
                VersionValue::Delete => None,
            });
        }
        let guard = self.inner.state.lock().unwrap();
        Ok(guard.mvcc.read(key, self.start_ts))
    }

    pub fn scan(&mut self) -> Result<Vec<(Vec<u8>, Vec<u8>)>, TxnError> {
        if self.status != TxnStatus::Active {
            return Err(TxnError::AlreadyFinished);
        }
        let guard = self.inner.state.lock().unwrap();
        let mut merged: BTreeMap<Vec<u8>, Vec<u8>> =
            guard.mvcc.scan(self.start_ts).into_iter().collect();
        drop(guard);

        for (key, val) in &self.write_set {
            match val {
                VersionValue::Put(v) => {
                    merged.insert(key.clone(), v.clone());
                }
                VersionValue::Delete => {
                    merged.remove(key);
                }
            }
        }
        for key in merged.keys() {
            self.read_set.insert(key.clone());
        }
        Ok(merged.into_iter().collect())
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> Result<(), TxnError> {
        if self.status != TxnStatus::Active {
            return Err(TxnError::AlreadyFinished);
        }
        if self.read_only {
            return Err(TxnError::ReadOnly);
        }
        self.write_set.insert(key, VersionValue::Put(value));
        Ok(())
    }

    pub fn delete(&mut self, key: Vec<u8>) -> Result<(), TxnError> {
        if self.status != TxnStatus::Active {
            return Err(TxnError::AlreadyFinished);
        }
        if self.read_only {
            return Err(TxnError::ReadOnly);
        }
        self.write_set.insert(key, VersionValue::Delete);
        Ok(())
    }

    pub fn read_set(&self) -> &BTreeSet<Vec<u8>> {
        &self.read_set
    }

    pub fn write_set_len(&self) -> usize {
        self.write_set.len()
    }

    pub fn commit(mut self) -> Result<Timestamp, TxnError> {
        if self.status != TxnStatus::Active {
            return Err(TxnError::AlreadyFinished);
        }

        let mut guard = self.inner.state.lock().unwrap();
        guard.active.remove(&self.id);
        guard.locks.release_all(self.id);

        if self.write_set.is_empty() {
            if self.inner.isolation == IsolationLevel::Serializable && !self.read_only {
                let mut t_out = false;
                let mut mark_c_in = Vec::new();
                for (idx, c) in guard.committed_ssi.iter().enumerate() {
                    if c.commit_ts > self.start_ts && sets_intersect(&self.read_set, &c.write_set) {
                        if c.out_conflict {
                            guard.stats.aborted += 1;
                            guard.stats.ssi_aborts += 1;
                            self.status = TxnStatus::Aborted;
                            return Err(TxnError::SerializationFailure);
                        }
                        t_out = true;
                        mark_c_in.push(idx);
                    }
                }
                for idx in mark_c_in {
                    guard.committed_ssi[idx].in_conflict = true;
                }
                if !self.read_set.is_empty() {
                    let ro_commit_ts = self.inner.tso.next();
                    guard.committed_ssi.push(CommittedSsiMeta {
                        commit_ts: ro_commit_ts,
                        read_set: self.read_set.clone(),
                        write_set: BTreeSet::new(),
                        in_conflict: false,
                        out_conflict: t_out,
                    });
                }
            }
            guard.stats.committed += 1;
            guard.stats.read_only_commits += 1;
            self.status = TxnStatus::Committed(self.start_ts);
            return Ok(self.start_ts);
        }

        for key in self.write_set.keys() {
            if let Some(latest_ts) = guard.mvcc.latest_commit_ts(key) {
                if latest_ts > self.start_ts {
                    guard.stats.aborted += 1;
                    guard.stats.conflicts += 1;
                    self.status = TxnStatus::Aborted;
                    return Err(TxnError::WriteWriteConflict {
                        key: key.clone(),
                        conflict_ts: latest_ts,
                    });
                }
            }
        }

        let write_keys: BTreeSet<Vec<u8>> = self.write_set.keys().cloned().collect();
        let mut t_in = false;
        let mut t_out = false;
        let mut mark_c_in = Vec::new();
        let mut mark_c_out = Vec::new();

        if self.inner.isolation == IsolationLevel::Serializable {
            for (idx, c) in guard.committed_ssi.iter().enumerate() {
                if c.commit_ts <= self.start_ts {
                    continue;
                }
                if sets_intersect(&self.read_set, &c.write_set) {
                    t_out = true;
                    mark_c_in.push(idx);
                    if c.out_conflict {
                        guard.stats.aborted += 1;
                        guard.stats.ssi_aborts += 1;
                        self.status = TxnStatus::Aborted;
                        return Err(TxnError::SerializationFailure);
                    }
                }
                if sets_intersect(&c.read_set, &write_keys) {
                    t_in = true;
                    mark_c_out.push(idx);
                    if c.in_conflict {
                        guard.stats.aborted += 1;
                        guard.stats.ssi_aborts += 1;
                        self.status = TxnStatus::Aborted;
                        return Err(TxnError::SerializationFailure);
                    }
                }
            }
            if t_in && t_out {
                guard.stats.aborted += 1;
                guard.stats.ssi_aborts += 1;
                self.status = TxnStatus::Aborted;
                return Err(TxnError::SerializationFailure);
            }
        }

        let commit_ts = self.inner.tso.next();
        let writes: Vec<(Vec<u8>, VersionValue)> = self
            .write_set
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        if let Some(wal) = guard.wal.as_mut() {
            let payload = encode_txn_payload(self.id, commit_ts, &writes);
            if let Err(err) = wal.append(WalOp::Put {
                key: TXN_WAL_KEY.to_vec(),
                value: payload,
            }) {
                guard.stats.aborted += 1;
                self.status = TxnStatus::Aborted;
                return Err(TxnError::Wal(err));
            }
        }

        guard.mvcc.apply_commit(self.id, commit_ts, &writes);

        if self.inner.isolation == IsolationLevel::Serializable {
            for idx in mark_c_in {
                guard.committed_ssi[idx].in_conflict = true;
            }
            for idx in mark_c_out {
                guard.committed_ssi[idx].out_conflict = true;
            }
            guard.committed_ssi.push(CommittedSsiMeta {
                commit_ts,
                read_set: self.read_set.clone(),
                write_set: write_keys,
                in_conflict: t_in,
                out_conflict: t_out,
            });
        }

        guard.stats.committed += 1;
        self.status = TxnStatus::Committed(commit_ts);
        Ok(commit_ts)
    }

    pub fn abort(mut self) {
        if self.status == TxnStatus::Active {
            let mut guard = self.inner.state.lock().unwrap();
            guard.active.remove(&self.id);
            guard.locks.release_all(self.id);
            guard.stats.aborted += 1;
            self.status = TxnStatus::Aborted;
        }
    }
}

impl Drop for Txn {
    fn drop(&mut self) {
        if self.status == TxnStatus::Active {
            let mut guard = self.inner.state.lock().unwrap();
            guard.active.remove(&self.id);
            guard.locks.release_all(self.id);
            guard.stats.aborted += 1;
            self.status = TxnStatus::Aborted;
        }
    }
}

pub struct TxnSelftestReport {
    pub seed: u64,
    pub txns: usize,
    pub committed: u64,
    pub conflicts: u64,
    pub aborted: u64,
    pub invariant_sum: u64,
    pub replay_txns: u64,
    pub snapshot_ok: bool,
    pub si_write_skew_observed: bool,
}

impl TxnSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.snapshot_ok
            && self.si_write_skew_observed
            && self.invariant_sum == 100_000
            && self.conflicts > 0
            && self.replay_txns > 0
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} txns={} committed={} conflicts={} aborted={} invariant_sum={} replay_txns={} snapshot_ok={} si_write_skew_observed={}\n",
            self.seed,
            self.txns,
            self.committed,
            self.conflicts,
            self.aborted,
            self.invariant_sum,
            self.replay_txns,
            self.snapshot_ok,
            self.si_write_skew_observed
        )
    }
}

pub struct SsiSelftestReport {
    pub seed: u64,
    pub txns: usize,
    pub committed: u64,
    pub ssi_aborts: u64,
    pub write_skew_blocked: bool,
    pub ro_anomaly_blocked: bool,
    pub deadlock_detected: bool,
    pub as_of_ok: bool,
    pub gc_removed: usize,
    pub gc_tombstones: usize,
}

impl SsiSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.write_skew_blocked
            && self.ro_anomaly_blocked
            && self.deadlock_detected
            && self.as_of_ok
            && self.ssi_aborts > 0
            && self.gc_removed > 0
            && self.gc_tombstones > 0
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} isolation=SSI txns={} committed={} ssi_aborts={} write_skew_blocked={} ro_anomaly_blocked={} deadlock_detected={} as_of_ok={} gc_removed={} gc_tombstones={}\n",
            self.seed,
            self.txns,
            self.committed,
            self.ssi_aborts,
            self.write_skew_blocked,
            self.ro_anomaly_blocked,
            self.deadlock_detected,
            self.as_of_ok,
            self.gc_removed,
            self.gc_tombstones
        )
    }
}

fn read_u64_ascii(bytes: &[u8]) -> u64 {
    std::str::from_utf8(bytes)
        .unwrap_or("0")
        .parse::<u64>()
        .unwrap_or(0)
}

pub fn selftest_txn(
    wal_path: &[u8],
    seed: u64,
    txns: usize,
) -> Result<TxnSelftestReport, TxnError> {
    let _ = std::fs::remove_file(String::from_utf8_lossy(wal_path).as_ref());
    let mut rng = Pcg32::new(seed, 0x5458_4e5f_5445_5354);
    let accounts = 10u64;
    let initial_each = 10_000u64;
    let expected_total = accounts * initial_each;

    let (committed, conflicts, aborted, snapshot_ok);
    {
        let mgr = TxnManager::open(wal_path)?;
        let mut init = mgr.begin();
        for acc in 0..accounts {
            init.put(
                format!("acct-{:02}", acc).into_bytes(),
                initial_each.to_string().into_bytes(),
            )?;
        }
        init.commit()?;

        let mut frozen_reader = mgr.begin();
        let initial_snap = frozen_reader.scan()?;

        for _ in 0..txns {
            let from = rng.below(accounts);
            let mut to = rng.below(accounts);
            if to == from {
                to = (from + 1) % accounts;
            }
            let k_from = format!("acct-{:02}", from).into_bytes();
            let k_to = format!("acct-{:02}", to).into_bytes();

            if rng.below(5) == 0 {
                let mut t1 = mgr.begin();
                let mut t2 = mgr.begin();
                let bal1 = read_u64_ascii(&t1.get(&k_from)?.unwrap());
                let bal2 = read_u64_ascii(&t2.get(&k_from)?.unwrap());
                let amt = 1 + rng.below(50).min(bal1.min(bal2));
                if bal1 >= amt && bal2 >= amt {
                    let b_to1 = read_u64_ascii(&t1.get(&k_to)?.unwrap());
                    let b_to2 = read_u64_ascii(&t2.get(&k_to)?.unwrap());
                    t1.put(k_from.clone(), (bal1 - amt).to_string().into_bytes())?;
                    t1.put(k_to.clone(), (b_to1 + amt).to_string().into_bytes())?;
                    t2.put(k_from.clone(), (bal2 - amt).to_string().into_bytes())?;
                    t2.put(k_to.clone(), (b_to2 + amt).to_string().into_bytes())?;
                    t1.commit()?;
                    assert!(matches!(
                        t2.commit(),
                        Err(TxnError::WriteWriteConflict { .. })
                    ));
                } else {
                    t1.abort();
                    t2.abort();
                }
            } else {
                let mut t = mgr.begin();
                let bal_from = read_u64_ascii(&t.get(&k_from)?.unwrap());
                let bal_to = read_u64_ascii(&t.get(&k_to)?.unwrap());
                let amt = 1 + rng.below(100);
                if bal_from >= amt {
                    t.put(k_from, (bal_from - amt).to_string().into_bytes())?;
                    t.put(k_to, (bal_to + amt).to_string().into_bytes())?;
                    if rng.below(10) == 0 {
                        t.abort();
                    } else {
                        t.commit()?;
                    }
                } else {
                    t.abort();
                }
            }
        }

        let after_snap = frozen_reader.scan()?;
        snapshot_ok = after_snap == initial_snap;
        frozen_reader.commit()?;

        let stats = mgr.stats();
        committed = stats.committed;
        conflicts = stats.conflicts;
        aborted = stats.aborted;

        let torn = encode_record(
            999_999,
            &WalOp::Put {
                key: TXN_WAL_KEY.to_vec(),
                value: b"torn-txn-tail".to_vec(),
            },
        );
        let raw = RawFile::open(wal_path).map_err(|e| TxnError::Wal(WalError::Sys(e)))?;
        raw.seek_end()
            .map_err(|e| TxnError::Wal(WalError::Sys(e)))?;
        raw.write_all(&torn[..torn.len() - 6])
            .map_err(|e| TxnError::Wal(WalError::Sys(e)))?;
        raw.fsync().map_err(|e| TxnError::Wal(WalError::Sys(e)))?;
    }

    let (invariant_sum, replay_txns) = {
        let mgr = TxnManager::open(wal_path)?;
        let replay_txns = mgr.stats().replayed_txns;
        let mut reader = mgr.begin();
        let rows = reader.scan()?;
        let sum: u64 = rows.iter().map(|(_, v)| read_u64_ascii(v)).sum();
        reader.commit()?;
        assert_eq!(sum, expected_total);
        (sum, replay_txns)
    };

    let si_write_skew_observed = {
        let mem = TxnManager::in_memory();
        let mut setup = mem.begin();
        setup.put(b"doc_a".to_vec(), b"on".to_vec())?;
        setup.put(b"doc_b".to_vec(), b"on".to_vec())?;
        setup.commit()?;

        let mut t1 = mem.begin();
        let mut t2 = mem.begin();
        let _ = t1.get(b"doc_a")?;
        let _ = t1.get(b"doc_b")?;
        let _ = t2.get(b"doc_a")?;
        let _ = t2.get(b"doc_b")?;
        t1.put(b"doc_a".to_vec(), b"off".to_vec())?;
        t2.put(b"doc_b".to_vec(), b"off".to_vec())?;
        t1.commit()?;
        t2.commit()?;

        let mut verify = mem.begin();
        verify.get(b"doc_a")? == Some(b"off".to_vec())
            && verify.get(b"doc_b")? == Some(b"off".to_vec())
    };

    let _ = std::fs::remove_file(String::from_utf8_lossy(wal_path).as_ref());

    Ok(TxnSelftestReport {
        seed,
        txns,
        committed,
        conflicts,
        aborted,
        invariant_sum,
        replay_txns,
        snapshot_ok,
        si_write_skew_observed,
    })
}

pub fn selftest_ssi(
    wal_path: &[u8],
    seed: u64,
    txns: usize,
) -> Result<SsiSelftestReport, TxnError> {
    let _ = std::fs::remove_file(String::from_utf8_lossy(wal_path).as_ref());
    let mgr = TxnManager::open_with_isolation(wal_path, IsolationLevel::Serializable)?;

    let write_skew_blocked = {
        let mut setup = mgr.begin();
        setup.put(b"doc_a".to_vec(), b"on".to_vec())?;
        setup.put(b"doc_b".to_vec(), b"on".to_vec())?;
        setup.commit()?;

        let mut t1 = mgr.begin();
        let mut t2 = mgr.begin();
        let _ = t1.get(b"doc_a")?;
        let _ = t1.get(b"doc_b")?;
        let _ = t2.get(b"doc_a")?;
        let _ = t2.get(b"doc_b")?;
        t1.put(b"doc_a".to_vec(), b"off".to_vec())?;
        t2.put(b"doc_b".to_vec(), b"off".to_vec())?;
        t1.commit()?;
        matches!(t2.commit(), Err(TxnError::SerializationFailure))
    };

    let ro_anomaly_blocked = {
        let ssi = TxnManager::in_memory_with_isolation(IsolationLevel::Serializable);
        let mut init = ssi.begin();
        init.put(b"x".to_vec(), b"0".to_vec())?;
        init.put(b"y".to_vec(), b"0".to_vec())?;
        init.commit()?;

        let mut t1_ro = ssi.begin();
        let mut t2 = ssi.begin();
        let mut t3 = ssi.begin();

        let _ = t1_ro.get(b"x")?;
        let _ = t2.get(b"y")?;
        t2.put(b"x".to_vec(), b"1".to_vec())?;
        t2.commit()?;

        t3.put(b"y".to_vec(), b"1".to_vec())?;
        t3.commit()?;

        matches!(t1_ro.commit(), Err(TxnError::SerializationFailure))
    };

    let deadlock_detected = {
        let mut l1 = mgr.begin();
        let mut l2 = mgr.begin();
        l1.acquire_lock(b"res_a", LockMode::Exclusive)?;
        l2.acquire_lock(b"res_b", LockMode::Exclusive)?;
        let _ = l1.acquire_lock(b"res_b", LockMode::Exclusive);
        let dl = matches!(
            l2.acquire_lock(b"res_a", LockMode::Exclusive),
            Err(TxnError::Deadlock { .. })
        );
        l1.abort();
        l2.abort();
        dl
    };

    let (as_of_ok, gc_removed, gc_tombstones) = {
        let mut w1 = mgr.begin();
        w1.put(b"hist".to_vec(), b"v1".to_vec())?;
        w1.put(b"ephemeral".to_vec(), b"alive".to_vec())?;
        let ts1 = w1.commit()?;

        let mut w2 = mgr.begin();
        w2.put(b"hist".to_vec(), b"v2".to_vec())?;
        w2.delete(b"ephemeral".to_vec())?;
        let ts2 = w2.commit()?;

        let mut w3 = mgr.begin();
        w3.put(b"hist".to_vec(), b"v3".to_vec())?;
        let ts3 = w3.commit()?;

        let mut pinned = mgr.begin_as_of(ts1);
        let ok1 = pinned.get(b"hist")? == Some(b"v1".to_vec())
            && mgr.read_as_of(b"hist", ts2) == Some(b"v2".to_vec())
            && mgr.read_as_of(b"hist", ts3) == Some(b"v3".to_vec())
            && pinned.put(b"hist".to_vec(), b"bad".to_vec()) == Err(TxnError::ReadOnly);

        let _ = mgr.gc();
        let still_visible_during_pin = pinned.get(b"hist")? == Some(b"v1".to_vec());
        pinned.commit()?;

        let gc_rep = mgr.gc();
        let ok = ok1
            && still_visible_during_pin
            && mgr.read_as_of(b"hist", ts3) == Some(b"v3".to_vec());
        (ok, gc_rep.versions_removed, gc_rep.tombstones_reclaimed)
    };

    let mut rng = Pcg32::new(seed, 0x5353_495f_5445_5354);
    for step in 0..txns {
        let ka = format!("s{}", rng.below(6)).into_bytes();
        let kb = format!("s{}", (rng.below(6) + 1) % 6).into_bytes();
        let mut a = mgr.begin();
        let mut b = mgr.begin();
        let _ = a.get(&ka)?;
        let _ = a.get(&kb)?;
        let _ = b.get(&ka)?;
        let _ = b.get(&kb)?;
        a.put(ka, format!("a-{}", step).into_bytes())?;
        b.put(kb, format!("b-{}", step).into_bytes())?;
        let _ = a.commit();
        let _ = b.commit();
    }

    let stats = mgr.stats();
    drop(mgr);
    let _ = std::fs::remove_file(String::from_utf8_lossy(wal_path).as_ref());

    Ok(SsiSelftestReport {
        seed,
        txns,
        committed: stats.committed,
        ssi_aborts: stats.ssi_aborts,
        write_skew_blocked,
        ro_anomaly_blocked,
        deadlock_detected,
        as_of_ok,
        gc_removed,
        gc_tombstones,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_wal(name: &str) -> Vec<u8> {
        format!("/tmp/michi-txn-test-{}-{}.wal", name, std::process::id()).into_bytes()
    }

    #[test]
    fn snapshot_isolation_repeatable_reads_and_ryow() {
        let mgr = TxnManager::in_memory();
        let mut t0 = mgr.begin();
        t0.put(b"x".to_vec(), b"v1".to_vec()).unwrap();
        t0.commit().unwrap();

        let mut reader = mgr.begin();
        assert_eq!(reader.get(b"x").unwrap(), Some(b"v1".to_vec()));

        let mut writer = mgr.begin();
        writer.put(b"x".to_vec(), b"v2".to_vec()).unwrap();
        assert_eq!(writer.get(b"x").unwrap(), Some(b"v2".to_vec()));
        writer.commit().unwrap();

        assert_eq!(reader.get(b"x").unwrap(), Some(b"v1".to_vec()));
        reader.commit().unwrap();

        let mut latest = mgr.begin();
        assert_eq!(latest.get(b"x").unwrap(), Some(b"v2".to_vec()));
        latest.commit().unwrap();
    }

    #[test]
    fn first_committer_wins_aborts_concurrent_writer() {
        let mgr = TxnManager::in_memory();
        let mut t1 = mgr.begin();
        let mut t2 = mgr.begin();

        t1.put(b"k".to_vec(), b"from-1".to_vec()).unwrap();
        t2.put(b"k".to_vec(), b"from-2".to_vec()).unwrap();

        t1.commit().unwrap();
        assert!(matches!(
            t2.commit(),
            Err(TxnError::WriteWriteConflict { .. })
        ));

        let mut r = mgr.begin();
        assert_eq!(r.get(b"k").unwrap(), Some(b"from-1".to_vec()));
        assert_eq!(mgr.stats().conflicts, 1);
    }

    #[test]
    fn aborted_and_dropped_txns_leave_no_trace() {
        let mgr = TxnManager::in_memory();
        {
            let mut dropped = mgr.begin();
            dropped.put(b"ghost".to_vec(), b"1".to_vec()).unwrap();
            assert_eq!(mgr.active_count(), 1);
        }
        assert_eq!(mgr.active_count(), 0);

        let mut explicit = mgr.begin();
        explicit.put(b"ghost2".to_vec(), b"2".to_vec()).unwrap();
        explicit.abort();

        let mut r = mgr.begin();
        assert_eq!(r.get(b"ghost").unwrap(), None);
        assert_eq!(r.get(b"ghost2").unwrap(), None);
        assert_eq!(mgr.stats().aborted, 2);
    }

    #[test]
    fn write_skew_allowed_in_si_and_blocked_in_ssi() {
        let si = TxnManager::in_memory_with_isolation(IsolationLevel::SnapshotIsolation);
        let mut s = si.begin();
        s.put(b"a".to_vec(), b"on".to_vec()).unwrap();
        s.put(b"b".to_vec(), b"on".to_vec()).unwrap();
        s.commit().unwrap();
        let mut si1 = si.begin();
        let mut si2 = si.begin();
        let _ = si1.get(b"a").unwrap();
        let _ = si1.get(b"b").unwrap();
        let _ = si2.get(b"a").unwrap();
        let _ = si2.get(b"b").unwrap();
        si1.put(b"a".to_vec(), b"off".to_vec()).unwrap();
        si2.put(b"b".to_vec(), b"off".to_vec()).unwrap();
        assert!(si1.commit().is_ok());
        assert!(si2.commit().is_ok());

        let ssi = TxnManager::in_memory_with_isolation(IsolationLevel::Serializable);
        let mut s = ssi.begin();
        s.put(b"a".to_vec(), b"on".to_vec()).unwrap();
        s.put(b"b".to_vec(), b"on".to_vec()).unwrap();
        s.commit().unwrap();
        let mut t1 = ssi.begin();
        let mut t2 = ssi.begin();
        let _ = t1.get(b"a").unwrap();
        let _ = t1.get(b"b").unwrap();
        let _ = t2.get(b"a").unwrap();
        let _ = t2.get(b"b").unwrap();
        t1.put(b"a".to_vec(), b"off".to_vec()).unwrap();
        t2.put(b"b".to_vec(), b"off".to_vec()).unwrap();
        assert!(t1.commit().is_ok());
        assert_eq!(t2.commit(), Err(TxnError::SerializationFailure));
        assert_eq!(ssi.stats().ssi_aborts, 1);
    }

    #[test]
    fn selftest_txn_preserves_transfer_invariant_across_restart() {
        let path = tmp_wal("selftest");
        let report = selftest_txn(&path, 42, 200).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }

    #[test]
    fn selftest_ssi_passes_all_checks() {
        let path = tmp_wal("selftest-ssi");
        let report = selftest_ssi(&path, 42, 120).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
