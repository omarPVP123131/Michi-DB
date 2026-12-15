use std::collections::BTreeMap;
use std::path::Path;

use michi_rng::Pcg32;
use michi_wal::{
    fault_arm, fault_clear, fault_counters, fault_reset_counters, FaultKind, ReplayMode, SyscallOp,
    Wal, WalError, WalOp,
};

use crate::lsm::{Lsm, LsmConfig, LsmError};
use crate::skiplist::Entry;
use crate::sstable::{SstBuilder, SstError, SstReader, FOOTER_LEN};

#[derive(Clone, Copy, Debug)]
pub struct CrashBenchConfig {
    pub seed: u64,
    pub kills: usize,
    pub corruption_trials: usize,
}

impl Default for CrashBenchConfig {
    fn default() -> Self {
        Self {
            seed: 42,
            kills: 10_000,
            corruption_trials: 200,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrashBenchReport {
    pub seed: u64,
    pub kills: usize,
    pub faults_injected: u64,
    pub confirmed_ops: u64,
    pub flushes_survived: u64,
    pub compactions_survived: u64,
    pub losses: u64,
    pub corruption_trials: usize,
    pub corruption_detected: usize,
    pub corrupt_reads: u64,
}

impl CrashBenchReport {
    pub fn is_ok(&self) -> bool {
        self.losses == 0
            && self.corrupt_reads == 0
            && self.faults_injected > 0
            && self.flushes_survived > 0
            && (self.kills < 100 || self.compactions_survived > 0)
            && self.corruption_detected == self.corruption_trials
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} kills={} faults_injected={} confirmed_ops={} flushes={} compactions={} corruption_detected={}/{} losses={} corrupt_reads={}\nverdict: {} pérdidas, {} lecturas corruptas\n",
            self.seed,
            self.kills,
            self.faults_injected,
            self.confirmed_ops,
            self.flushes_survived,
            self.compactions_survived,
            self.corruption_detected,
            self.corruption_trials,
            self.losses,
            self.corrupt_reads,
            self.losses,
            self.corrupt_reads
        )
    }
}

fn verify_lsm_against_reference(
    lsm: &mut Lsm,
    confirmed: &mut BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    ambiguous: Option<(Vec<u8>, Option<Vec<u8>>)>,
) -> Result<(u64, u64), LsmError> {
    let mut losses = 0u64;
    let mut corrupt_reads = 0u64;

    if let Some((amb_key, attempted_val)) = ambiguous {
        let prior = confirmed.get(&amb_key).cloned().unwrap_or(None);
        let actual = lsm.get(&amb_key)?;
        if actual == attempted_val {
            confirmed.insert(amb_key, attempted_val);
        } else if actual == prior {
        } else {
            corrupt_reads += 1;
        }
    }

    let expected_live: Vec<(Vec<u8>, Vec<u8>)> = confirmed
        .iter()
        .filter_map(|(k, v)| v.as_ref().map(|val| (k.clone(), val.clone())))
        .collect();

    let actual_live = lsm.scan()?;
    if actual_live != expected_live {
        let actual_map: BTreeMap<Vec<u8>, Vec<u8>> = actual_live.into_iter().collect();
        for (k, exp_v) in &expected_live {
            match actual_map.get(k) {
                None => losses += 1,
                Some(got) if got != exp_v => corrupt_reads += 1,
                Some(_) => {}
            }
        }
        for (k, _) in &actual_map {
            if confirmed.get(k).and_then(|v| v.as_ref()).is_none() {
                corrupt_reads += 1;
            }
        }
    }

    Ok((losses, corrupt_reads))
}

fn run_corruption_suite(
    dir: &Path,
    seed: u64,
    trials: usize,
) -> Result<(usize, u64), LsmError> {
    let mut rng = Pcg32::new(seed, 0x434f_5252_5550_5453);
    let mut detected = 0usize;
    let mut corrupt_reads = 0u64;

    let corrupt_dir = dir.join("corrupt-suite");
    let _ = std::fs::remove_dir_all(&corrupt_dir);
    std::fs::create_dir_all(&corrupt_dir).map_err(|e| LsmError::Io(e.to_string()))?;

    let wal_path = corrupt_dir.join("base.wal");
    let wal_bytes = wal_path.to_string_lossy().as_bytes().to_vec();
    {
        let (mut wal, _) = Wal::open(&wal_bytes, ReplayMode::Strict).map_err(LsmError::Wal)?;
        for i in 0..8u64 {
            wal.append(WalOp::Put {
                key: format!("wk{:02}", i).into_bytes(),
                value: format!("wval-{:02}-payload", i).into_bytes(),
            })
            .map_err(LsmError::Wal)?;
        }
    }
    let clean_wal = std::fs::read(&wal_path).map_err(|e| LsmError::Io(e.to_string()))?;

    let sst_path = corrupt_dir.join("base.sst");
    let sst_bytes = sst_path.to_string_lossy().as_bytes().to_vec();
    let mut sst_entries = Vec::new();
    for i in 0..32u64 {
        sst_entries.push((
            format!("sk{:03}", i).into_bytes(),
            i + 1,
            Entry::Value(format!("sval-{:03}-checksum-guard", i).into_bytes()),
        ));
    }
    SstBuilder::write_from_entries(&sst_bytes, 0, 128, &sst_entries).map_err(LsmError::Sst)?;
    let clean_sst = std::fs::read(&sst_path).map_err(|e| LsmError::Io(e.to_string()))?;

    let manifest_dir = corrupt_dir.join("manifest-base");
    let config = LsmConfig {
        memtable_flush_bytes: 256,
        block_size: 128,
        l0_compaction_trigger: 4,
        l1_max_bytes: 2048,
        level_size_multiplier: 2,
        target_sst_bytes: 1024,
        seed,
    };
    {
        let mut lsm = Lsm::open(&manifest_dir, config)?;
        for i in 0..10u64 {
            lsm.put(
                format!("mk{:02}", i).into_bytes(),
                format!("mval-{:02}", i).into_bytes(),
            )?;
        }
        lsm.flush()?;
    }
    let clean_manifest =
        std::fs::read(manifest_dir.join("MANIFEST")).map_err(|e| LsmError::Io(e.to_string()))?;

    let probe_wal = corrupt_dir.join("probe.wal");
    let probe_wal_bytes = probe_wal.to_string_lossy().as_bytes().to_vec();
    let probe_sst = corrupt_dir.join("probe.sst");
    let probe_sst_bytes = probe_sst.to_string_lossy().as_bytes().to_vec();
    let manifest_file = manifest_dir.join("MANIFEST");

    for trial in 0..trials {
        let bit = 1u8 << (rng.below(8) as u8);
        match trial % 3 {
            0 => {
                let mut mutated = clean_wal.clone();
                let pos = rng.below(mutated.len() as u64) as usize;
                mutated[pos] ^= bit;
                std::fs::write(&probe_wal, &mutated).map_err(|e| LsmError::Io(e.to_string()))?;
                match Wal::open(&probe_wal_bytes, ReplayMode::Strict) {
                    Err(WalError::Corrupted { .. }) => detected += 1,
                    _ => corrupt_reads += 1,
                }
            }
            1 => {
                let mut mutated = clean_sst.clone();
                let pos = rng.below(mutated.len() as u64) as usize;
                mutated[pos] ^= bit;
                std::fs::write(&probe_sst, &mutated).map_err(|e| LsmError::Io(e.to_string()))?;
                let caught = match SstReader::open(&probe_sst_bytes) {
                    Err(
                        SstError::BadMagic
                        | SstError::UnsupportedVersion(_)
                        | SstError::CorruptedFooter
                        | SstError::CorruptedIndex
                        | SstError::CorruptedBloom,
                    ) => true,
                    Ok(reader) => {
                        let _ = FOOTER_LEN;
                        matches!(reader.iter_all(), Err(SstError::CorruptedBlock { .. }))
                    }
                    Err(_) => true,
                };
                if caught {
                    detected += 1;
                } else {
                    corrupt_reads += 1;
                }
            }
            _ => {
                let mut mutated = clean_manifest.clone();
                let pos = rng.below(mutated.len() as u64) as usize;
                mutated[pos] ^= bit;
                std::fs::write(&manifest_file, &mutated)
                    .map_err(|e| LsmError::Io(e.to_string()))?;
                match Lsm::open(&manifest_dir, config) {
                    Err(LsmError::CorruptedManifest) => detected += 1,
                    _ => corrupt_reads += 1,
                }
            }
        }
    }

    let _ = std::fs::remove_dir_all(&corrupt_dir);
    Ok((detected, corrupt_reads))
}

pub fn run_crash_bench(dir: &Path, cfg: CrashBenchConfig) -> Result<CrashBenchReport, LsmError> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| LsmError::Io(e.to_string()))?;

    fault_clear();
    fault_reset_counters();

    let mut rng = Pcg32::new(cfg.seed, 0x4352_4153_485f_424e);
    let mut confirmed_ops = 0u64;
    let mut flushes_survived = 0u64;
    let mut compactions_survived = 0u64;
    let mut total_losses = 0u64;
    let mut total_corrupt = 0u64;

    let lsm_cfg = LsmConfig {
        memtable_flush_bytes: 512,
        block_size: 192,
        l0_compaction_trigger: 3,
        l1_max_bytes: 1536,
        level_size_multiplier: 2,
        target_sst_bytes: 768,
        seed: cfg.seed,
    };

    let kills_per_epoch = 200usize;
    let mut kills_done = 0usize;
    let mut epoch = 0usize;

    while kills_done < cfg.kills {
        let epoch_dir = dir.join(format!("epoch-{}", epoch));
        let _ = std::fs::remove_dir_all(&epoch_dir);
        let mut confirmed: BTreeMap<Vec<u8>, Option<Vec<u8>>> = BTreeMap::new();
        let mut lsm = Lsm::open(&epoch_dir, lsm_cfg)?;

        let target_kills = (cfg.kills - kills_done).min(kills_per_epoch);
        for _ in 0..target_kills {
            let clean_ops = 1 + rng.below(2);
            for _ in 0..clean_ops {
                let key = format!("k{:03}", rng.below(32)).into_bytes();
                if rng.below(5) == 0 {
                    lsm.delete(key.clone())?;
                    confirmed.insert(key, None);
                } else {
                    let val = format!("v-{:016x}", rng.next_u64()).into_bytes();
                    lsm.put(key.clone(), val.clone())?;
                    confirmed.insert(key, Some(val));
                }
                confirmed_ops += 1;
            }

            let key = format!("k{:03}", rng.below(32)).into_bytes();
            let is_delete = rng.below(5) == 0;
            let value = if is_delete {
                None
            } else {
                Some(format!("v-{:016x}", rng.next_u64()).into_bytes())
            };

            let fault_choice = rng.below(6);
            let after = rng.below(4);
            match fault_choice {
                0 => {
                    let cut = 1 + (rng.below(24) as usize);
                    fault_arm(
                        Some(SyscallOp::Write),
                        after,
                        FaultKind::PartialWrite { max_bytes: cut },
                    );
                }
                1 => {
                    fault_arm(Some(SyscallOp::Write), after, FaultKind::Eio);
                }
                2 => {
                    fault_arm(Some(SyscallOp::Fsync), after, FaultKind::Eio);
                }
                3 => {
                    fault_arm(Some(SyscallOp::Open), after, FaultKind::Eio);
                }
                4 => {
                    fault_arm(Some(SyscallOp::Truncate), after, FaultKind::Eio);
                }
                _ => {
                    fault_arm(None, after, FaultKind::Eio);
                }
            }

            let op_res = match &value {
                Some(v) => lsm.put(key.clone(), v.clone()),
                None => lsm.delete(key.clone()),
            };

            fault_clear();

            let stats = lsm.stats();
            let ambiguous = match op_res {
                Ok(_) => {
                    confirmed_ops += 1;
                    confirmed.insert(key, value);
                    None
                }
                Err(_) => Some((key, value)),
            };

            flushes_survived += stats.flushes;
            compactions_survived += stats.compactions;

            drop(lsm);

            lsm = Lsm::open(&epoch_dir, lsm_cfg)?;
            let (losses, corrupt) =
                verify_lsm_against_reference(&mut lsm, &mut confirmed, ambiguous)?;
            total_losses += losses;
            total_corrupt += corrupt;
            kills_done += 1;
        }

        drop(lsm);
        let _ = std::fs::remove_dir_all(&epoch_dir);
        epoch += 1;
    }

    let faults_injected = fault_counters().injected;
    let (corruption_detected, suite_corrupt) =
        run_corruption_suite(dir, cfg.seed, cfg.corruption_trials)?;
    total_corrupt += suite_corrupt;

    let _ = std::fs::remove_dir_all(dir);

    Ok(CrashBenchReport {
        seed: cfg.seed,
        kills: kills_done,
        faults_injected,
        confirmed_ops,
        flushes_survived,
        compactions_survived,
        losses: total_losses,
        corruption_trials: cfg.corruption_trials,
        corruption_detected,
        corrupt_reads: total_corrupt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn syscall_fault_injection_preserves_durability_and_catches_corruption() {
        let dir = PathBuf::from(format!("/tmp/michi-crash-test-{}", std::process::id()));
        let report = run_crash_bench(
            &dir,
            CrashBenchConfig {
                seed: 42,
                kills: 150,
                corruption_trials: 60,
            },
        )
        .unwrap();
        assert!(report.is_ok(), "{}", report.render());
        assert_eq!(report.losses, 0);
        assert_eq!(report.corrupt_reads, 0);
        assert_eq!(report.corruption_detected, 60);
    }
}
