use std::collections::BTreeMap;

use michi_core::NodeId;

use crate::hlc::HlcTimestamp;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PnCounter {
    pos: BTreeMap<NodeId, u64>,
    neg: BTreeMap<NodeId, u64>,
}

impl PnCounter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn inc(&mut self, node: NodeId, delta: u64) {
        let entry = self.pos.entry(node).or_insert(0);
        *entry = entry.saturating_add(delta);
    }

    pub fn dec(&mut self, node: NodeId, delta: u64) {
        let entry = self.neg.entry(node).or_insert(0);
        *entry = entry.saturating_add(delta);
    }

    pub fn value(&self) -> i128 {
        let p: i128 = self.pos.values().map(|&v| v as i128).sum();
        let n: i128 = self.neg.values().map(|&v| v as i128).sum();
        p - n
    }

    pub fn merge(&mut self, other: &PnCounter) {
        for (&node, &val) in &other.pos {
            let cur = self.pos.entry(node).or_insert(0);
            if val > *cur {
                *cur = val;
            }
        }
        for (&node, &val) in &other.neg {
            let cur = self.neg.entry(node).or_insert(0);
            if val > *cur {
                *cur = val;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LwwRegister<T: Clone + PartialEq + Eq> {
    value: T,
    ts: HlcTimestamp,
    writer: NodeId,
}

impl<T: Clone + PartialEq + Eq> LwwRegister<T> {
    pub fn new(value: T, ts: HlcTimestamp, writer: NodeId) -> Self {
        Self { value, ts, writer }
    }

    pub fn value(&self) -> &T {
        &self.value
    }

    pub fn ts(&self) -> HlcTimestamp {
        self.ts
    }

    pub fn set(&mut self, value: T, ts: HlcTimestamp, writer: NodeId) {
        if (ts, writer) > (self.ts, self.writer) {
            self.value = value;
            self.ts = ts;
            self.writer = writer;
        }
    }

    pub fn merge(&mut self, other: &Self) {
        if (other.ts, other.writer) > (self.ts, self.writer) {
            self.value = other.value.clone();
            self.ts = other.ts;
            self.writer = other.writer;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscrowError {
    UnknownRegion,
    InsufficientQuota { available: u64, requested: u64 },
}

#[derive(Clone, Debug)]
pub struct EscrowQuota {
    total_budget: u64,
    quotas: BTreeMap<String, u64>,
    used: BTreeMap<String, u64>,
    transfers: u64,
}

impl EscrowQuota {
    pub fn new(regions: &[&str], total_budget: u64) -> Self {
        let mut quotas = BTreeMap::new();
        let mut used = BTreeMap::new();
        if !regions.is_empty() {
            let base = total_budget / (regions.len() as u64);
            let rem = total_budget % (regions.len() as u64);
            for (i, &r) in regions.iter().enumerate() {
                let extra = if (i as u64) < rem { 1 } else { 0 };
                quotas.insert(r.to_string(), base + extra);
                used.insert(r.to_string(), 0);
            }
        }
        Self {
            total_budget,
            quotas,
            used,
            transfers: 0,
        }
    }

    pub fn consume_local(&mut self, region: &str, amount: u64) -> Result<u64, EscrowError> {
        let avail = *self.quotas.get(region).ok_or(EscrowError::UnknownRegion)?;
        if avail < amount {
            return Err(EscrowError::InsufficientQuota {
                available: avail,
                requested: amount,
            });
        }
        *self.quotas.get_mut(region).unwrap() -= amount;
        *self.used.get_mut(region).unwrap() += amount;
        Ok(avail - amount)
    }

    pub fn transfer_quota(
        &mut self,
        from: &str,
        to: &str,
        amount: u64,
    ) -> Result<(), EscrowError> {
        let avail = *self.quotas.get(from).ok_or(EscrowError::UnknownRegion)?;
        if !self.quotas.contains_key(to) {
            return Err(EscrowError::UnknownRegion);
        }
        if avail < amount {
            return Err(EscrowError::InsufficientQuota {
                available: avail,
                requested: amount,
            });
        }
        *self.quotas.get_mut(from).unwrap() -= amount;
        *self.quotas.get_mut(to).unwrap() += amount;
        self.transfers += 1;
        Ok(())
    }

    pub fn quota_of(&self, region: &str) -> u64 {
        self.quotas.get(region).copied().unwrap_or(0)
    }

    pub fn total_used(&self) -> u64 {
        self.used.values().sum()
    }

    pub fn total_remaining(&self) -> u64 {
        self.quotas.values().sum()
    }

    pub fn total_budget(&self) -> u64 {
        self.total_budget
    }

    pub fn transfers(&self) -> u64 {
        self.transfers
    }

    pub fn invariant_holds(&self) -> bool {
        self.total_used() <= self.total_budget
            && self.total_used() + self.total_remaining() == self.total_budget
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pn_counter_and_lww_satisfy_semilattice_laws() {
        let mut a = PnCounter::new();
        let mut b = PnCounter::new();
        let mut c = PnCounter::new();
        a.inc(1, 10);
        a.dec(1, 3);
        b.inc(2, 7);
        b.dec(2, 2);
        c.inc(3, 5);
        c.dec(1, 4);

        let mut ab = a.clone();
        ab.merge(&b);
        let mut ba = b.clone();
        ba.merge(&a);
        assert_eq!(ab, ba);

        let mut ab_c = ab.clone();
        ab_c.merge(&c);
        let mut bc = b.clone();
        bc.merge(&c);
        let mut a_bc = a.clone();
        a_bc.merge(&bc);
        assert_eq!(ab_c, a_bc);

        let mut idem = ab_c.clone();
        idem.merge(&ab_c);
        assert_eq!(idem, ab_c);
        assert_eq!(ab_c.value(), 10 - 4 + 7 - 2 + 5);

        let r1 = LwwRegister::new("old", HlcTimestamp::new(100, 0), 1);
        let r2 = LwwRegister::new("tie-win", HlcTimestamp::new(100, 0), 2);
        let mut m1 = r1.clone();
        m1.merge(&r2);
        let mut m2 = r2.clone();
        m2.merge(&r1);
        assert_eq!(m1, m2);
        assert_eq!(*m1.value(), "tie-win");
    }

    #[test]
    fn escrow_preserves_global_budget_without_overdraft() {
        let mut eq = EscrowQuota::new(&["us", "eu", "latam"], 100);
        assert_eq!(eq.quota_of("us"), 34);
        assert_eq!(eq.consume_local("us", 30), Ok(4));
        assert!(matches!(
            eq.consume_local("us", 10),
            Err(EscrowError::InsufficientQuota { .. })
        ));
        eq.transfer_quota("eu", "us", 15).unwrap();
        assert_eq!(eq.consume_local("us", 10), Ok(9));
        assert!(eq.invariant_holds());
        assert_eq!(eq.total_used(), 40);
        assert_eq!(eq.total_remaining(), 60);
    }
}
