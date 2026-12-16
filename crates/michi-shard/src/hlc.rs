#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct HlcTimestamp {
    pub physical_ms: u64,
    pub logical: u32,
}

impl HlcTimestamp {
    pub const ZERO: HlcTimestamp = HlcTimestamp {
        physical_ms: 0,
        logical: 0,
    };

    pub fn new(physical_ms: u64, logical: u32) -> Self {
        Self {
            physical_ms,
            logical,
        }
    }

    pub fn pack(&self) -> u128 {
        ((self.physical_ms as u128) << 32) | (self.logical as u128)
    }
}

#[derive(Clone, Debug)]
pub struct Hlc {
    last: HlcTimestamp,
    max_offset_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HlcError {
    ClockDriftExceeded { drift_ms: u64, max_ms: u64 },
}

impl Hlc {
    pub fn new(initial_ms: u64, max_offset_ms: u64) -> Self {
        Self {
            last: HlcTimestamp::new(initial_ms, 0),
            max_offset_ms,
        }
    }

    pub fn last(&self) -> HlcTimestamp {
        self.last
    }

    pub fn now(&mut self, wall_ms: u64) -> HlcTimestamp {
        let prev = self.last;
        if wall_ms > prev.physical_ms {
            self.last = HlcTimestamp::new(wall_ms, 0);
        } else {
            self.last = HlcTimestamp::new(prev.physical_ms, prev.logical.saturating_add(1));
        }
        self.last
    }

    pub fn receive(
        &mut self,
        wall_ms: u64,
        remote: HlcTimestamp,
    ) -> Result<HlcTimestamp, HlcError> {
        if remote.physical_ms > wall_ms.saturating_add(self.max_offset_ms) {
            return Err(HlcError::ClockDriftExceeded {
                drift_ms: remote.physical_ms - wall_ms,
                max_ms: self.max_offset_ms,
            });
        }

        let prev = self.last;
        let max_phys = wall_ms.max(prev.physical_ms).max(remote.physical_ms);
        let logical = if max_phys == prev.physical_ms && max_phys == remote.physical_ms {
            prev.logical.max(remote.logical).saturating_add(1)
        } else if max_phys == prev.physical_ms {
            prev.logical.saturating_add(1)
        } else if max_phys == remote.physical_ms {
            remote.logical.saturating_add(1)
        } else {
            0
        };
        self.last = HlcTimestamp::new(max_phys, logical);
        Ok(self.last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hlc_is_strictly_monotonic_under_backward_wall_jumps_and_remote_skew() {
        let mut a = Hlc::new(1000, 500);
        let mut b = Hlc::new(900, 500);

        let t1 = a.now(1000);
        let t2 = a.now(950);
        assert!(t2 > t1);
        assert_eq!(t2.physical_ms, 1000);
        assert!(t2.logical > t1.logical);

        let t3 = b.receive(910, t2).unwrap();
        assert!(t3 > t2);
        assert_eq!(t3.physical_ms, 1000);

        let t4 = b.now(900);
        assert!(t4 > t3);

        let too_far = HlcTimestamp::new(5000, 0);
        assert!(matches!(
            b.receive(1000, too_far),
            Err(HlcError::ClockDriftExceeded { .. })
        ));
    }
}
