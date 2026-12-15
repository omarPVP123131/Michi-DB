use std::collections::VecDeque;

fn erfc_approx(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let poly = t
        * (-z * z
            - 1.26551223
            + t * (1.00002368
                + t * (0.37409196
                    + t * (0.09678418
                        + t * (-0.18628806
                            + t * (0.27886807
                                + t * (-1.13520398
                                    + t * (1.48851587
                                        + t * (-0.82215223 + t * 0.17087277)))))))))
            .exp();
    if x >= 0.0 {
        poly
    } else {
        2.0 - poly
    }
}

#[derive(Clone, Debug)]
pub struct PhiAccrualDetector {
    max_samples: usize,
    min_std_dev: f64,
    intervals: VecDeque<f64>,
    last_heartbeat: Option<u64>,
}

impl PhiAccrualDetector {
    pub fn new(max_samples: usize, min_std_dev: f64) -> Self {
        Self {
            max_samples: max_samples.max(4),
            min_std_dev: min_std_dev.max(1.0),
            intervals: VecDeque::new(),
            last_heartbeat: None,
        }
    }

    pub fn heartbeat(&mut self, now_ms: u64) {
        if let Some(prev) = self.last_heartbeat {
            if now_ms >= prev {
                let delta = (now_ms - prev) as f64;
                if self.intervals.len() >= self.max_samples {
                    self.intervals.pop_front();
                }
                self.intervals.push_back(delta);
            }
        }
        self.last_heartbeat = Some(now_ms);
    }

    pub fn mean(&self) -> f64 {
        if self.intervals.is_empty() {
            return 100.0;
        }
        let sum: f64 = self.intervals.iter().sum();
        sum / (self.intervals.len() as f64)
    }

    pub fn std_dev(&self) -> f64 {
        if self.intervals.len() < 2 {
            return self.min_std_dev;
        }
        let m = self.mean();
        let var: f64 = self
            .intervals
            .iter()
            .map(|&v| {
                let d = v - m;
                d * d
            })
            .sum::<f64>()
            / (self.intervals.len() as f64);
        var.sqrt().max(self.min_std_dev)
    }

    pub fn phi(&self, now_ms: u64) -> f64 {
        let last = match self.last_heartbeat {
            Some(t) => t,
            None => return 0.0,
        };
        let elapsed = now_ms.saturating_sub(last) as f64;
        let mean = self.mean();
        let sigma = self.std_dev();
        let z = (elapsed - mean) / (sigma * std::f64::consts::SQRT_2);
        let p_later = (0.5 * erfc_approx(z)).max(1e-16);
        -p_later.log10()
    }

    pub fn is_suspect(&self, now_ms: u64, threshold: f64) -> bool {
        self.phi(now_ms) >= threshold
    }
}

#[cfg(test)]
mod tests {
    use super::PhiAccrualDetector;

    #[test]
    fn phi_stays_low_under_regular_heartbeats_and_spikes_on_silence() {
        let mut det = PhiAccrualDetector::new(32, 15.0);
        for i in 0..20u64 {
            let jitter = (i % 3) * 5;
            det.heartbeat(i * 100 + jitter);
        }
        let last = 19 * 100 + (19 % 3) * 5;
        assert!(det.phi(last + 80) < 1.0);
        assert!(!det.is_suspect(last + 110, 8.0));
        assert!(det.phi(last + 600) >= 8.0);
        assert!(det.is_suspect(last + 600, 8.0));
    }
}
