use michi_rng::Pcg32;

use crate::hlc::{Hlc, HlcTimestamp};
use crate::percolator::{LockResolution, PercolatorCluster, PercolatorError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuorumPolicy {
    pub n: usize,
    pub r: usize,
    pub w: usize,
}

impl QuorumPolicy {
    pub fn new(n: usize, r: usize, w: usize) -> Option<Self> {
        if n == 0 || r == 0 || w == 0 || r > n || w > n {
            return None;
        }
        Some(Self { n, r, w })
    }

    pub fn is_strong(&self) -> bool {
        self.r + self.w > self.n
    }

    pub fn write_satisfied(&self, acks: usize) -> bool {
        acks >= self.w
    }

    pub fn read_satisfied(&self, acks: usize) -> bool {
        acks >= self.r
    }
}

pub fn gsi_key(index_name: &str, indexed_value: &[u8], primary_key: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"idx:");
    out.extend_from_slice(index_name.as_bytes());
    out.push(b':');
    out.extend_from_slice(indexed_value);
    out.push(b':');
    out.extend_from_slice(primary_key);
    out
}

pub fn gsi_prefix(index_name: &str, indexed_value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"idx:");
    out.extend_from_slice(index_name.as_bytes());
    out.push(b':');
    out.extend_from_slice(indexed_value);
    out.push(b':');
    out
}

pub fn put_with_gsi(
    cluster: &mut PercolatorCluster,
    index_name: &str,
    pk: Vec<u8>,
    new_val: Vec<u8>,
) -> Result<HlcTimestamp, PercolatorError> {
    let read_ts = cluster.now_ts();
    let old_val = cluster.read_with_recovery(&pk, read_ts)?;
    let mut writes: Vec<(Vec<u8>, Option<Vec<u8>>)> = Vec::new();
    writes.push((pk.clone(), Some(new_val.clone())));
    if let Some(old) = old_val {
        if old != new_val {
            writes.push((gsi_key(index_name, &old, &pk), None));
        }
    }
    writes.push((gsi_key(index_name, &new_val, &pk), Some(pk)));
    cluster.execute_2pc(&writes)
}

pub fn delete_with_gsi(
    cluster: &mut PercolatorCluster,
    index_name: &str,
    pk: Vec<u8>,
) -> Result<HlcTimestamp, PercolatorError> {
    let read_ts = cluster.now_ts();
    let old_val = cluster.read_with_recovery(&pk, read_ts)?;
    let mut writes: Vec<(Vec<u8>, Option<Vec<u8>>)> = vec![(pk.clone(), None)];
    if let Some(old) = old_val {
        writes.push((gsi_key(index_name, &old, &pk), None));
    }
    cluster.execute_2pc(&writes)
}

pub fn query_gsi(
    cluster: &mut PercolatorCluster,
    index_name: &str,
    indexed_value: &[u8],
) -> Result<Vec<Vec<u8>>, PercolatorError> {
    let ts = cluster.now_ts();
    let prefix = gsi_prefix(index_name, indexed_value);
    let rows = cluster.scan_prefix(&prefix, ts)?;
    Ok(rows.into_iter().map(|(_, pk)| pk).collect())
}

pub struct DistTxnSelftestReport {
    pub seed: u64,
    pub shards: usize,
    pub committed_txns: u64,
    pub invariant_sum: u64,
    pub crash_rollback_ok: bool,
    pub crash_rollforward_ok: bool,
    pub gsi_consistent: bool,
    pub hlc_causal_ok: bool,
    pub quorums_ok: bool,
    pub active_locks: usize,
}

impl DistTxnSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.invariant_sum == 100_000
            && self.crash_rollback_ok
            && self.crash_rollforward_ok
            && self.gsi_consistent
            && self.hlc_causal_ok
            && self.quorums_ok
            && self.active_locks == 0
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} shards={} committed={} invariant_sum={} crash_rollback={} crash_rollforward={} gsi_ok={} hlc_ok={} quorums_ok={} active_locks={}\n",
            self.seed,
            self.shards,
            self.committed_txns,
            self.invariant_sum,
            self.crash_rollback_ok,
            self.crash_rollforward_ok,
            self.gsi_consistent,
            self.hlc_causal_ok,
            self.quorums_ok,
            self.active_locks
        )
    }
}

fn parse_u64(b: &[u8]) -> u64 {
    std::str::from_utf8(b)
        .unwrap_or("0")
        .parse::<u64>()
        .unwrap_or(0)
}

pub fn selftest_distributed_txns(seed: u64) -> Result<DistTxnSelftestReport, PercolatorError> {
    let mut rng = Pcg32::new(seed, 0x3250_435f_484c_4331);

    let mut h1 = Hlc::new(1000, 500);
    let mut h2 = Hlc::new(900, 500);
    let a = h1.now(1000);
    let b = h1.now(920);
    let c = h2.receive(900, b).unwrap();
    let d = h2.now(880);
    let hlc_causal_ok = a < b && b < c && c < d;

    let q_strong = QuorumPolicy::new(5, 3, 3).unwrap();
    let q_fast_read = QuorumPolicy::new(5, 2, 4).unwrap();
    let q_eventual = QuorumPolicy::new(5, 2, 2).unwrap();
    let quorums_ok = q_strong.is_strong() && q_fast_read.is_strong() && !q_eventual.is_strong();

    let mut cluster = PercolatorCluster::new(6, 2000, 50);
    let accounts = 10u64;
    let init_writes: Vec<(Vec<u8>, Option<Vec<u8>>)> = (0..accounts)
        .map(|i| (format!("acct:{:02}", i).into_bytes(), Some(b"10000".to_vec())))
        .collect();
    cluster.execute_2pc(&init_writes)?;

    for _ in 0..80 {
        cluster.advance_wall(1);
        let from = rng.below(accounts);
        let mut to = rng.below(accounts);
        if to == from {
            to = (from + 1) % accounts;
        }
        let kf = format!("acct:{:02}", from).into_bytes();
        let kt = format!("acct:{:02}", to).into_bytes();
        let rts = cluster.now_ts();
        let bf = parse_u64(&cluster.read(&kf, rts)?.unwrap());
        let bt = parse_u64(&cluster.read(&kt, rts)?.unwrap());
        let amt = 1 + rng.below(100);
        if bf >= amt {
            cluster.execute_2pc(&[
                (kf, Some((bf - amt).to_string().into_bytes())),
                (kt, Some((bt + amt).to_string().into_bytes())),
            ])?;
        }
    }

    let rts_pre = cluster.now_ts();
    let b0 = parse_u64(&cluster.read(b"acct:00", rts_pre)?.unwrap());
    let b1 = parse_u64(&cluster.read(b"acct:01", rts_pre)?.unwrap());
    let _ = cluster.prewrite_all(&[
        (b"acct:00".to_vec(), Some((b0 - 50).to_string().into_bytes())),
        (b"acct:01".to_vec(), Some((b1 + 50).to_string().into_bytes())),
    ])?;
    cluster.advance_wall(60);
    let rb = cluster.resolve_lock(b"acct:01");
    let ts_after_rb = cluster.now_ts();
    let crash_rollback_ok = rb == LockResolution::RolledBack
        && parse_u64(&cluster.read_with_recovery(b"acct:00", ts_after_rb)?.unwrap()) == b0
        && parse_u64(&cluster.read_with_recovery(b"acct:01", ts_after_rb)?.unwrap()) == b1;

    let (st_rf, prim_rf) = cluster.prewrite_all(&[
        (b"acct:00".to_vec(), Some((b0 - 25).to_string().into_bytes())),
        (b"acct:01".to_vec(), Some((b1 + 25).to_string().into_bytes())),
    ])?;
    let cts_rf = cluster.commit_primary_only(&prim_rf, st_rf)?;
    cluster.advance_wall(60);
    let rf = cluster.resolve_lock(b"acct:01");
    let ts_after_rf = cluster.now_ts();
    let crash_rollforward_ok = rf == LockResolution::RolledForward { commit_ts: cts_rf }
        && parse_u64(&cluster.read(b"acct:00", ts_after_rf)?.unwrap()) == b0 - 25
        && parse_u64(&cluster.read(b"acct:01", ts_after_rf)?.unwrap()) == b1 + 25;

    let sum_ts = cluster.now_ts();
    let mut invariant_sum = 0u64;
    for i in 0..accounts {
        let k = format!("acct:{:02}", i).into_bytes();
        invariant_sum += parse_u64(&cluster.read(&k, sum_ts)?.unwrap());
    }

    put_with_gsi(&mut cluster, "city", b"u:1".to_vec(), b"cdmx".to_vec())?;
    put_with_gsi(&mut cluster, "city", b"u:2".to_vec(), b"cdmx".to_vec())?;
    put_with_gsi(&mut cluster, "city", b"u:3".to_vec(), b"mty".to_vec())?;
    put_with_gsi(&mut cluster, "city", b"u:2".to_vec(), b"gdl".to_vec())?;
    delete_with_gsi(&mut cluster, "city", b"u:3".to_vec())?;

    let cdmx = query_gsi(&mut cluster, "city", b"cdmx")?;
    let gdl = query_gsi(&mut cluster, "city", b"gdl")?;
    let mty = query_gsi(&mut cluster, "city", b"mty")?;
    let gsi_consistent =
        cdmx == vec![b"u:1".to_vec()] && gdl == vec![b"u:2".to_vec()] && mty.is_empty();

    Ok(DistTxnSelftestReport {
        seed,
        shards: 6,
        committed_txns: cluster.committed_txns(),
        invariant_sum,
        crash_rollback_ok,
        crash_rollforward_ok,
        gsi_consistent,
        hlc_causal_ok,
        quorums_ok,
        active_locks: cluster.total_active_locks(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distributed_txns_2pc_gsi_hlc_and_quorums_pass() {
        let report = selftest_distributed_txns(42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
