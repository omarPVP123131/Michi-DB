use std::collections::BTreeMap;

use michi_rng::Pcg32;

use crate::crdt::{EscrowQuota, LwwRegister, PnCounter};
use crate::hlc::{Hlc, HlcTimestamp};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GeoError {
    UnknownRegion(String),
    TimestampNotClosed {
        requested: HlcTimestamp,
        closed: HlcTimestamp,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacementRule {
    pub prefix: Vec<u8>,
    pub home_region: String,
    pub replica_regions: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct GeoReplica {
    region: String,
    versions: BTreeMap<Vec<u8>, Vec<(HlcTimestamp, Option<Vec<u8>>)>>,
    closed_ts: HlcTimestamp,
}

impl GeoReplica {
    pub fn new(region: &str) -> Self {
        Self {
            region: region.to_string(),
            versions: BTreeMap::new(),
            closed_ts: HlcTimestamp::ZERO,
        }
    }

    pub fn region(&self) -> &str {
        &self.region
    }

    pub fn closed_ts(&self) -> HlcTimestamp {
        self.closed_ts
    }

    pub fn apply(&mut self, key: Vec<u8>, value: Option<Vec<u8>>, commit_ts: HlcTimestamp) {
        let chain = self.versions.entry(key).or_insert_with(Vec::new);
        chain.push((commit_ts, value));
    }

    pub fn advance_closed_ts(&mut self, ts: HlcTimestamp) {
        if ts > self.closed_ts {
            self.closed_ts = ts;
        }
    }

    pub fn read_latest(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.versions
            .get(key)
            .and_then(|chain| chain.last())
            .and_then(|(_, v)| v.clone())
    }

    pub fn follower_read(
        &self,
        key: &[u8],
        as_of: HlcTimestamp,
    ) -> Result<Option<Vec<u8>>, GeoError> {
        if as_of > self.closed_ts {
            return Err(GeoError::TimestampNotClosed {
                requested: as_of,
                closed: self.closed_ts,
            });
        }
        let chain = match self.versions.get(key) {
            Some(c) => c,
            None => return Ok(None),
        };
        let pos = chain.partition_point(|(ts, _)| *ts <= as_of);
        if pos == 0 {
            return Ok(None);
        }
        Ok(chain[pos - 1].1.clone())
    }
}

pub struct GeoCluster {
    rules: Vec<PlacementRule>,
    default_region: String,
    replicas: BTreeMap<String, GeoReplica>,
    latencies: BTreeMap<(String, String), u64>,
    hlc: Hlc,
    wall_ms: u64,
    local_reads: u64,
    remote_reads: u64,
}

impl GeoCluster {
    pub fn new(region_names: &[&str], default_region: &str, initial_ms: u64) -> Self {
        let mut replicas = BTreeMap::new();
        for &r in region_names {
            replicas.insert(r.to_string(), GeoReplica::new(r));
        }
        let mut latencies = BTreeMap::new();
        for &a in region_names {
            for &b in region_names {
                let lat = if a == b { 1 } else { 110 };
                latencies.insert((a.to_string(), b.to_string()), lat);
            }
        }
        Self {
            rules: Vec::new(),
            default_region: default_region.to_string(),
            replicas,
            latencies,
            hlc: Hlc::new(initial_ms, 500),
            wall_ms: initial_ms,
            local_reads: 0,
            remote_reads: 0,
        }
    }

    pub fn add_rule(&mut self, rule: PlacementRule) {
        self.rules.push(rule);
    }

    pub fn home_region_for(&self, key: &[u8]) -> String {
        self.rules
            .iter()
            .filter(|r| key.starts_with(&r.prefix))
            .max_by_key(|r| r.prefix.len())
            .map(|r| r.home_region.clone())
            .unwrap_or_else(|| self.default_region.clone())
    }

    pub fn replica_regions_for(&self, key: &[u8]) -> Vec<String> {
        self.rules
            .iter()
            .filter(|r| key.starts_with(&r.prefix))
            .max_by_key(|r| r.prefix.len())
            .map(|r| r.replica_regions.clone())
            .unwrap_or_else(|| self.replicas.keys().cloned().collect())
    }

    pub fn put(&mut self, key: Vec<u8>, value: Vec<u8>) -> HlcTimestamp {
        self.wall_ms += 1;
        let ts = self.hlc.now(self.wall_ms);
        let targets = self.replica_regions_for(&key);
        for r in targets {
            if let Some(rep) = self.replicas.get_mut(&r) {
                rep.apply(key.clone(), Some(value.clone()), ts);
            }
        }
        ts
    }

    pub fn close_timestamps(&mut self) -> HlcTimestamp {
        self.wall_ms += 1;
        let closed = self.hlc.now(self.wall_ms);
        for rep in self.replicas.values_mut() {
            rep.advance_closed_ts(closed);
        }
        closed
    }

    pub fn follower_read_strict(
        &self,
        region: &str,
        key: &[u8],
        as_of: HlcTimestamp,
    ) -> Result<Option<Vec<u8>>, GeoError> {
        let rep = self
            .replicas
            .get(region)
            .ok_or_else(|| GeoError::UnknownRegion(region.to_string()))?;
        rep.follower_read(key, as_of)
    }

    pub fn read_from(
        &mut self,
        client_region: &str,
        key: &[u8],
        as_of: Option<HlcTimestamp>,
    ) -> Result<(Option<Vec<u8>>, u64), GeoError> {
        if !self.replicas.contains_key(client_region) {
            return Err(GeoError::UnknownRegion(client_region.to_string()));
        }
        if let Some(ts) = as_of {
            if let Ok(val) = self.replicas[client_region].follower_read(key, ts) {
                self.local_reads += 1;
                return Ok((val, 1));
            }
        }
        let home = self.home_region_for(key);
        let lat = *self
            .latencies
            .get(&(client_region.to_string(), home.clone()))
            .unwrap_or(&110);
        let val = self.replicas[&home].read_latest(key);
        if client_region == home {
            self.local_reads += 1;
        } else {
            self.remote_reads += 1;
        }
        Ok((val, lat))
    }

    pub fn local_reads(&self) -> u64 {
        self.local_reads
    }

    pub fn remote_reads(&self) -> u64 {
        self.remote_reads
    }
}

pub struct GeoSelftestReport {
    pub seed: u64,
    pub regions: usize,
    pub local_reads: u64,
    pub remote_reads: u64,
    pub follower_reject_ok: bool,
    pub crdt_laws_ok: bool,
    pub escrow_used: u64,
    pub escrow_budget: u64,
    pub escrow_transfers: u64,
    pub escrow_invariant_ok: bool,
}

impl GeoSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.local_reads >= 3
            && self.remote_reads >= 1
            && self.follower_reject_ok
            && self.crdt_laws_ok
            && self.escrow_invariant_ok
            && self.escrow_used > 0
            && self.escrow_used <= self.escrow_budget
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} regions={} local_reads={} remote_reads={} follower_reject_ok={} crdt_laws_ok={} escrow_used={} escrow_budget={} escrow_transfers={} escrow_invariant_ok={}\n",
            self.seed,
            self.regions,
            self.local_reads,
            self.remote_reads,
            self.follower_reject_ok,
            self.crdt_laws_ok,
            self.escrow_used,
            self.escrow_budget,
            self.escrow_transfers,
            self.escrow_invariant_ok
        )
    }
}

pub fn selftest_geo(seed: u64) -> Result<GeoSelftestReport, GeoError> {
    let regions = ["us-east", "eu-west", "latam-south"];
    let mut cluster = GeoCluster::new(&regions, "us-east", 5000);
    let all_regs: Vec<String> = regions.iter().map(|s| s.to_string()).collect();

    cluster.add_rule(PlacementRule {
        prefix: b"eu:".to_vec(),
        home_region: "eu-west".to_string(),
        replica_regions: all_regs.clone(),
    });
    cluster.add_rule(PlacementRule {
        prefix: b"latam:".to_vec(),
        home_region: "latam-south".to_string(),
        replica_regions: all_regs.clone(),
    });
    cluster.add_rule(PlacementRule {
        prefix: b"us:".to_vec(),
        home_region: "us-east".to_string(),
        replica_regions: all_regs,
    });

    let ts1 = cluster.put(b"eu:user1".to_vec(), b"berlin".to_vec());
    let _ts2 = cluster.put(b"latam:user2".to_vec(), b"cdmx".to_vec());
    let _ts3 = cluster.put(b"us:user3".to_vec(), b"nyc".to_vec());

    let closed = cluster.close_timestamps();
    let ts_after = cluster.put(b"eu:user1".to_vec(), b"munich".to_vec());

    let follower_reject_ok = matches!(
        cluster.follower_read_strict("latam-south", b"eu:user1", ts_after),
        Err(GeoError::TimestampNotClosed { .. })
    );

    let (val_local1, lat1) = cluster.read_from("latam-south", b"eu:user1", Some(closed))?;
    let (val_local2, lat2) = cluster.read_from("us-east", b"latam:user2", Some(closed))?;
    let (val_local3, lat3) = cluster.read_from("eu-west", b"eu:user1", None)?;
    let (val_remote, lat_rem) = cluster.read_from("latam-south", b"eu:user1", None)?;
    assert_eq!(val_local1, Some(b"berlin".to_vec()));
    assert_eq!(val_local2, Some(b"cdmx".to_vec()));
    assert_eq!(val_local3, Some(b"munich".to_vec()));
    assert_eq!(val_remote, Some(b"munich".to_vec()));
    assert_eq!(lat1, 1);
    assert_eq!(lat2, 1);
    assert_eq!(lat3, 1);
    assert!(lat_rem > 10);
    let _ = ts1;

    let mut c1 = PnCounter::new();
    let mut c2 = PnCounter::new();
    c1.inc(1, 50);
    c1.dec(1, 10);
    c2.inc(2, 30);
    c2.dec(2, 5);
    let mut m12 = c1.clone();
    m12.merge(&c2);
    let mut m21 = c2.clone();
    m21.merge(&c1);
    let mut idem = m12.clone();
    idem.merge(&m12);
    let r1 = LwwRegister::new("a", HlcTimestamp::new(10, 0), 1);
    let r2 = LwwRegister::new("b", HlcTimestamp::new(12, 0), 2);
    let mut rm = r1.clone();
    rm.merge(&r2);
    let crdt_laws_ok = m12 == m21 && m12 == idem && m12.value() == 65 && *rm.value() == "b";

    let mut rng = Pcg32::new(seed, 0x4553_4352_4f57_5331);
    let mut escrow = EscrowQuota::new(&regions, 1000);
    for _ in 0..120 {
        let r_idx = rng.below(3) as usize;
        let region = regions[r_idx];
        let amt = 1 + rng.below(25);
        if escrow.consume_local(region, amt).is_err() {
            let donor = regions
                .iter()
                .copied()
                .max_by_key(|&r| escrow.quota_of(r))
                .unwrap();
            let avail = escrow.quota_of(donor);
            if donor != region && avail >= amt {
                let move_amt = amt.max(avail / 2);
                let _ = escrow.transfer_quota(donor, region, move_amt);
                let _ = escrow.consume_local(region, amt);
            }
        }
    }

    Ok(GeoSelftestReport {
        seed,
        regions: regions.len(),
        local_reads: cluster.local_reads(),
        remote_reads: cluster.remote_reads(),
        follower_reject_ok,
        crdt_laws_ok,
        escrow_used: escrow.total_used(),
        escrow_budget: escrow.total_budget(),
        escrow_transfers: escrow.transfers(),
        escrow_invariant_ok: escrow.invariant_holds(),
    })
}

#[cfg(test)]
mod tests {
    use super::selftest_geo;

    #[test]
    fn geo_follower_reads_crdts_and_escrow_pass() {
        let report = selftest_geo(42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
