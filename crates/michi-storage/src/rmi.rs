use michi_rng::Pcg32;

#[derive(Clone, Copy, Debug)]
pub struct LinearModel {
    pub slope: f64,
    pub intercept: f64,
}

impl LinearModel {
    pub fn fit(points: &[(f64, f64)]) -> Self {
        let n = points.len();
        if n == 0 {
            return Self {
                slope: 0.0,
                intercept: 0.0,
            };
        }
        if n == 1 {
            return Self {
                slope: 0.0,
                intercept: points[0].1,
            };
        }
        let nf = n as f64;
        let mut sx = 0.0f64;
        let mut sy = 0.0f64;
        for &(x, y) in points {
            sx += x;
            sy += y;
        }
        let mx = sx / nf;
        let my = sy / nf;
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        for &(x, y) in points {
            let dx = x - mx;
            num += dx * (y - my);
            den += dx * dx;
        }
        let slope = if den <= 1e-18 { 0.0 } else { num / den };
        let intercept = my - slope * mx;
        Self { slope, intercept }
    }

    #[inline]
    pub fn predict(&self, x: f64) -> f64 {
        self.slope * x + self.intercept
    }
}

#[derive(Clone, Copy, Debug)]
struct LeafModel {
    model: LinearModel,
    min_err: isize,
    max_err: isize,
    count: usize,
}

pub struct RmiIndex {
    len: usize,
    min_key: u64,
    max_key: u64,
    root: LinearModel,
    leaves: Vec<LeafModel>,
}

impl RmiIndex {
    pub fn build(keys: &[u64], num_models: usize) -> Result<Self, &'static str> {
        if keys.is_empty() {
            return Err("rmi requires non-empty sorted keys");
        }
        for w in keys.windows(2) {
            if w[1] < w[0] {
                return Err("rmi requires sorted keys");
            }
        }
        let num_models = num_models.max(1);
        let len = keys.len();
        let min_key = keys[0];
        let max_key = keys[len - 1];

        let root_points: Vec<(f64, f64)> = keys
            .iter()
            .enumerate()
            .map(|(i, &k)| ((k - min_key) as f64, (i as f64) * (num_models as f64) / (len as f64)))
            .collect();
        let root = LinearModel::fit(&root_points);

        let mut buckets: Vec<Vec<(f64, f64, usize)>> = vec![Vec::new(); num_models];
        for (i, &k) in keys.iter().enumerate() {
            let x = (k - min_key) as f64;
            let b = Self::bucket_for(&root, num_models, x);
            buckets[b].push((x, i as f64, i));
        }

        let mut leaves = Vec::with_capacity(num_models);
        for bucket in &buckets {
            if bucket.is_empty() {
                leaves.push(LeafModel {
                    model: LinearModel {
                        slope: 0.0,
                        intercept: 0.0,
                    },
                    min_err: 0,
                    max_err: 0,
                    count: 0,
                });
                continue;
            }
            let pts: Vec<(f64, f64)> = bucket.iter().map(|&(x, y, _)| (x, y)).collect();
            let model = LinearModel::fit(&pts);
            let mut min_err = 0isize;
            let mut max_err = 0isize;
            for &(x, _, pos) in bucket {
                let pred = Self::clamp_pred(model.predict(x), len);
                let err = (pos as isize) - (pred as isize);
                if err < min_err {
                    min_err = err;
                }
                if err > max_err {
                    max_err = err;
                }
            }
            leaves.push(LeafModel {
                model,
                min_err,
                max_err,
                count: bucket.len(),
            });
        }

        Ok(Self {
            len,
            min_key,
            max_key,
            root,
            leaves,
        })
    }

    #[inline]
    fn bucket_for(root: &LinearModel, num_models: usize, x: f64) -> usize {
        let raw = root.predict(x);
        if raw <= 0.0 {
            0
        } else {
            let idx = raw as usize;
            if idx >= num_models {
                num_models - 1
            } else {
                idx
            }
        }
    }

    #[inline]
    fn clamp_pred(pred: f64, len: usize) -> usize {
        if pred <= 0.0 {
            0
        } else {
            let p = pred as usize;
            if p >= len {
                len - 1
            } else {
                p
            }
        }
    }

    pub fn num_models(&self) -> usize {
        self.leaves.len()
    }

    pub fn memory_bytes(&self) -> usize {
        48 + self.leaves.len() * std::mem::size_of::<LeafModel>()
    }

    pub fn max_abs_error(&self) -> usize {
        self.leaves
            .iter()
            .map(|l| l.min_err.unsigned_abs().max(l.max_err.unsigned_abs()))
            .max()
            .unwrap_or(0)
    }

    pub fn lookup(&self, keys: &[u64], target: u64) -> (Option<usize>, usize) {
        if keys.len() != self.len || target < self.min_key || target > self.max_key {
            return (None, 1);
        }
        let x = (target - self.min_key) as f64;
        let b = Self::bucket_for(&self.root, self.leaves.len(), x);
        let leaf = &self.leaves[b];
        if leaf.count == 0 {
            return (None, 0);
        }
        let pred = Self::clamp_pred(leaf.model.predict(x), self.len) as isize;
        let lo = (pred + leaf.min_err).clamp(0, (self.len - 1) as isize) as usize;
        let hi = (pred + leaf.max_err).clamp(0, (self.len - 1) as isize) as usize;
        bounded_binary_search(keys, lo, hi, target)
    }
}

pub fn encode_key_prefix_u64(key: &[u8]) -> u64 {
    let mut buf = [0u8; 8];
    let take = key.len().min(8);
    buf[..take].copy_from_slice(&key[..take]);
    u64::from_be_bytes(buf)
}

pub fn binary_search_counted(keys: &[u64], target: u64) -> (Option<usize>, usize) {
    if keys.is_empty() {
        return (None, 0);
    }
    bounded_binary_search(keys, 0, keys.len() - 1, target)
}

fn bounded_binary_search(
    keys: &[u64],
    mut lo: usize,
    mut hi: usize,
    target: u64,
) -> (Option<usize>, usize) {
    let mut cmps = 0usize;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        cmps += 1;
        let k = keys[mid];
        if k == target {
            return (Some(mid), cmps);
        }
        if k < target {
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }
    (None, cmps)
}

pub struct RmiReport {
    pub seed: u64,
    pub keys_per_dist: usize,
    pub num_models: usize,
    pub queries_total: usize,
    pub mismatches: usize,
    pub bsearch_avg_cmps: f64,
    pub rmi_avg_cmps: f64,
    pub cmp_reduction: f64,
    pub index_bytes: usize,
    pub max_error_uniform: usize,
    pub max_error_skewed: usize,
    pub max_error_ts: usize,
}

impl RmiReport {
    pub fn is_ok(&self) -> bool {
        self.keys_per_dist == 50_000
            && self.mismatches == 0
            && self.cmp_reduction > 2.0
            && self.rmi_avg_cmps < self.bsearch_avg_cmps
    }

    pub fn render(&self) -> String {
        format!(
            "seed={} keys={} models={} queries={} mismatches={} bsearch_avg_cmps={:.2} rmi_avg_cmps={:.2} cmp_reduction={:.2}x index_bytes={} max_err=({},{},{})\n",
            self.seed,
            self.keys_per_dist,
            self.num_models,
            self.queries_total,
            self.mismatches,
            self.bsearch_avg_cmps,
            self.rmi_avg_cmps,
            self.cmp_reduction,
            self.index_bytes,
            self.max_error_uniform,
            self.max_error_skewed,
            self.max_error_ts
        )
    }
}

fn eval_distribution(
    keys: &[u64],
    num_models: usize,
    rng: &mut Pcg32,
) -> Result<(usize, usize, usize, usize, usize, usize), &'static str> {
    let rmi = RmiIndex::build(keys, num_models)?;
    let mut mismatches = 0usize;
    let mut bs_cmps = 0usize;
    let mut rmi_cmps = 0usize;
    let mut queries = 0usize;

    for _ in 0..2000 {
        let idx = (rng.next_u32() as usize) % keys.len();
        let target = keys[idx];
        let (got_bs, c_bs) = binary_search_counted(keys, target);
        let (got_rmi, c_rmi) = rmi.lookup(keys, target);
        bs_cmps += c_bs;
        rmi_cmps += c_rmi;
        queries += 1;
        if got_bs != got_rmi || got_rmi.map(|p| keys[p]) != Some(target) {
            mismatches += 1;
        }
    }

    for _ in 0..1000 {
        let idx = (rng.next_u32() as usize) % (keys.len() - 1);
        let target = keys[idx].saturating_add(1);
        let (got_bs, c_bs) = binary_search_counted(keys, target);
        let (got_rmi, c_rmi) = rmi.lookup(keys, target);
        bs_cmps += c_bs;
        rmi_cmps += c_rmi;
        queries += 1;
        if got_bs.is_some() != got_rmi.is_some() {
            mismatches += 1;
        } else if let (Some(a), Some(b)) = (got_bs, got_rmi) {
            if keys[a] != keys[b] {
                mismatches += 1;
            }
        }
    }

    Ok((
        mismatches,
        bs_cmps,
        rmi_cmps,
        queries,
        rmi.memory_bytes(),
        rmi.max_abs_error(),
    ))
}

pub fn selftest_rmi(seed: u64) -> Result<RmiReport, &'static str> {
    let mut rng = Pcg32::new(seed, 28);
    let n = 50_000usize;
    let num_models = 512usize;

    let mut uniform = Vec::with_capacity(n);
    let mut cur = 10u64;
    for _ in 0..n {
        cur += 1 + (rng.next_u32() % 20) as u64;
        uniform.push(cur);
    }

    let mut skewed = Vec::with_capacity(n);
    cur = 100u64;
    for i in 0..n {
        let gap = if i % 5000 == 0 {
            50_000
        } else if i % 100 < 80 {
            2
        } else {
            15 + (rng.next_u32() % 40) as u64
        };
        cur += gap;
        skewed.push(cur);
    }

    let mut ts_keys = Vec::with_capacity(n);
    cur = 1_700_000_000u64;
    for _ in 0..n {
        cur += 1 + (rng.next_u32() % 8) as u64;
        ts_keys.push(cur);
    }

    let (m1, bs1, r1, q1, bytes, err1) = eval_distribution(&uniform, num_models, &mut rng)?;
    let (m2, bs2, r2, q2, _, err2) = eval_distribution(&skewed, num_models, &mut rng)?;
    let (m3, bs3, r3, q3, _, err3) = eval_distribution(&ts_keys, num_models, &mut rng)?;

    let queries_total = q1 + q2 + q3;
    let bsearch_avg_cmps = ((bs1 + bs2 + bs3) as f64) / (queries_total as f64);
    let rmi_avg_cmps = ((r1 + r2 + r3) as f64) / (queries_total as f64);
    let cmp_reduction = bsearch_avg_cmps / rmi_avg_cmps.max(1e-9);

    Ok(RmiReport {
        seed,
        keys_per_dist: n,
        num_models,
        queries_total,
        mismatches: m1 + m2 + m3,
        bsearch_avg_cmps,
        rmi_avg_cmps,
        cmp_reduction,
        index_bytes: bytes,
        max_error_uniform: err1,
        max_error_skewed: err2,
        max_error_ts: err3,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rmi_exact_on_50k_uniform_skewed_and_timestamps() {
        let report = selftest_rmi(42).unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }

    #[test]
    fn rmi_prefix_encoding_preserves_lexicographic_order() {
        let a = encode_key_prefix_u64(b"acc:0001");
        let b = encode_key_prefix_u64(b"acc:0002");
        let c = encode_key_prefix_u64(b"usr:0001");
        assert!(a < b && b < c);
    }
}
