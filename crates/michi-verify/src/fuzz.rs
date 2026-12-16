use michi_rng::Pcg32;

const COV_MAP_SIZE: usize = 4096;

pub struct CoverageMap {
    edges: Vec<u8>,
    prev_loc: u32,
}

impl Default for CoverageMap {
    fn default() -> Self {
        Self::new()
    }
}

impl CoverageMap {
    pub fn new() -> Self {
        Self {
            edges: vec![0u8; COV_MAP_SIZE],
            prev_loc: 0,
        }
    }

    pub fn reset_trace(&mut self) {
        self.prev_loc = 0;
    }

    pub fn hit(&mut self, loc: u32) {
        let idx = ((self.prev_loc ^ loc) as usize) % COV_MAP_SIZE;
        self.edges[idx] = self.edges[idx].saturating_add(1);
        self.prev_loc = loc >> 1;
    }

    pub fn merge_and_count_new(&mut self, other: &CoverageMap) -> usize {
        let mut new_edges = 0usize;
        for (dst, &src) in self.edges.iter_mut().zip(other.edges.iter()) {
            if src > 0 && *dst == 0 {
                new_edges += 1;
            }
            *dst = dst.saturating_add(src);
        }
        new_edges
    }

    pub fn unique_edges(&self) -> usize {
        self.edges.iter().filter(|&&b| b > 0).count()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BugArtifact {
    pub seed: u64,
    pub iteration: usize,
    pub bug: &'static str,
    pub raw_input: Vec<u8>,
    pub minimized_input: Vec<u8>,
}

impl BugArtifact {
    pub fn encode_replay(&self) -> String {
        let mut hex = String::with_capacity(self.minimized_input.len() * 2);
        for &b in &self.minimized_input {
            hex.push_str(&format!("{:02x}", b));
        }
        format!(
            "seed={} iter={} bug=\"{}\" raw_len={} min_len={} hex={}",
            self.seed,
            self.iteration,
            self.bug,
            self.raw_input.len(),
            self.minimized_input.len(),
            hex
        )
    }

    pub fn replay<F>(&self, mut target: F) -> Result<(), &'static str>
    where
        F: FnMut(&[u8], &mut CoverageMap) -> Result<(), &'static str>,
    {
        let mut cov = CoverageMap::new();
        target(&self.minimized_input, &mut cov)
    }
}

pub struct FuzzReport {
    pub seed: u64,
    pub iterations: usize,
    pub corpus_size: usize,
    pub unique_edges: usize,
    pub bug: Option<BugArtifact>,
}

const INTERESTING_BYTES: [u8; 8] = [0x00, 0x01, 0x0f, 0x20, 0x7f, 0x80, 0xfe, 0xff];

fn mutate(rng: &mut Pcg32, corpus: &[Vec<u8>]) -> Vec<u8> {
    let base_idx = if corpus.len() > 1 && (rng.next_u32() & 1) == 0 {
        corpus.len() - 1
    } else {
        (rng.next_u32() as usize) % corpus.len()
    };
    let mut buf = corpus[base_idx].clone();
    let edits = 1 + ((rng.next_u32() % 2) as usize);
    for _ in 0..edits {
        let op = rng.next_u32() % 7;
        match op {
            0 if !buf.is_empty() => {
                let pos = (rng.next_u32() as usize) % buf.len();
                let bit = 1u8 << (rng.next_u32() % 8);
                buf[pos] ^= bit;
            }
            1 if !buf.is_empty() => {
                let pos = (rng.next_u32() as usize) % buf.len();
                buf[pos] = INTERESTING_BYTES[(rng.next_u32() as usize) % INTERESTING_BYTES.len()];
            }
            2 if !buf.is_empty() => {
                let pos = (rng.next_u32() as usize) % buf.len();
                let delta = 1u8 + ((rng.next_u32() % 4) as u8);
                if (rng.next_u32() & 1) == 0 {
                    buf[pos] = buf[pos].wrapping_add(delta);
                } else {
                    buf[pos] = buf[pos].wrapping_sub(delta);
                }
            }
            3 if buf.len() < 96 => {
                let pos = if buf.is_empty() {
                    0
                } else {
                    (rng.next_u32() as usize) % (buf.len() + 1)
                };
                let b = (rng.next_u32() & 0xff) as u8;
                buf.insert(pos, b);
            }
            4 if buf.len() > 1 => {
                let pos = (rng.next_u32() as usize) % buf.len();
                buf.remove(pos);
            }
            5 if corpus.len() > 1 => {
                let other = &corpus[(rng.next_u32() as usize) % corpus.len()];
                if !other.is_empty() {
                    let cut1 = if buf.is_empty() {
                        0
                    } else {
                        (rng.next_u32() as usize) % buf.len()
                    };
                    let cut2 = (rng.next_u32() as usize) % other.len();
                    buf.truncate(cut1);
                    buf.extend_from_slice(&other[cut2..]);
                    buf.truncate(96);
                }
            }
            _ => {
                if !buf.is_empty() {
                    let pos = (rng.next_u32() as usize) % buf.len();
                    buf[pos] = (rng.next_u32() & 0xff) as u8;
                } else {
                    buf.push((rng.next_u32() & 0xff) as u8);
                }
            }
        }
    }
    buf
}

pub fn shrink_input<F>(raw: &[u8], expected_bug: &'static str, mut target: F) -> Vec<u8>
where
    F: FnMut(&[u8], &mut CoverageMap) -> Result<(), &'static str>,
{
    let mut best = raw.to_vec();
    let mut cov = CoverageMap::new();
    let mut improved = true;
    while improved {
        improved = false;
        let mut i = 0usize;
        while i < best.len() {
            let mut cand = best.clone();
            cand.remove(i);
            cov.reset_trace();
            if target(&cand, &mut cov) == Err(expected_bug) {
                best = cand;
                improved = true;
            } else {
                i += 1;
            }
        }
    }
    best
}

pub fn run_fuzzer<F>(
    seed: u64,
    initial_seeds: Vec<Vec<u8>>,
    iterations: usize,
    mut target: F,
) -> FuzzReport
where
    F: FnMut(&[u8], &mut CoverageMap) -> Result<(), &'static str>,
{
    let mut rng = Pcg32::new(seed, 0xf022);
    let mut corpus = if initial_seeds.is_empty() {
        vec![vec![0u8]]
    } else {
        initial_seeds
    };
    let mut global_cov = CoverageMap::new();

    for input in &corpus {
        let mut local = CoverageMap::new();
        if let Err(bug) = target(input, &mut local) {
            let minimized = shrink_input(input, bug, &mut target);
            global_cov.merge_and_count_new(&local);
            return FuzzReport {
                seed,
                iterations: 0,
                corpus_size: corpus.len(),
                unique_edges: global_cov.unique_edges(),
                bug: Some(BugArtifact {
                    seed,
                    iteration: 0,
                    bug,
                    raw_input: input.clone(),
                    minimized_input: minimized,
                }),
            };
        }
        global_cov.merge_and_count_new(&local);
    }

    for iter in 1..=iterations {
        let candidate = mutate(&mut rng, &corpus);
        let mut local = CoverageMap::new();
        match target(&candidate, &mut local) {
            Ok(()) => {
                if global_cov.merge_and_count_new(&local) > 0 && corpus.len() < 256 {
                    corpus.push(candidate);
                }
            }
            Err(bug) => {
                global_cov.merge_and_count_new(&local);
                let minimized = shrink_input(&candidate, bug, &mut target);
                return FuzzReport {
                    seed,
                    iterations: iter,
                    corpus_size: corpus.len(),
                    unique_edges: global_cov.unique_edges(),
                    bug: Some(BugArtifact {
                        seed,
                        iteration: iter,
                        bug,
                        raw_input: candidate,
                        minimized_input: minimized,
                    }),
                };
            }
        }
    }

    FuzzReport {
        seed,
        iterations,
        corpus_size: corpus.len(),
        unique_edges: global_cov.unique_edges(),
        bug: None,
    }
}

pub fn fuzz_frame_parser(input: &[u8], cov: &mut CoverageMap) -> Result<(), &'static str> {
    cov.hit(1);
    if input.is_empty() {
        cov.hit(2);
        return Ok(());
    }
    if input.len() >= 4 && &input[0..4] == b"MCHI" {
        cov.hit(3);
        if input.len() >= 6 {
            cov.hit(4);
            let version = input[4];
            let kind = input[5];
            match version {
                1 => cov.hit(5),
                2 => cov.hit(6),
                _ => cov.hit(7),
            }
            match kind {
                0 => cov.hit(8),
                1 => cov.hit(9),
                2 => cov.hit(10),
                _ => cov.hit(11),
            }
            if input.len() > 8 {
                cov.hit(12);
                let mut acc = 0u8;
                for &b in &input[6..] {
                    acc = acc.wrapping_add(b);
                }
                if acc == 0xaa {
                    cov.hit(13);
                }
            }
        }
    } else if input[0] == b'S' {
        cov.hit(20);
        if input.starts_with(b"SELECT") {
            cov.hit(21);
        }
    } else if input[0] == b'P' {
        cov.hit(30);
        if input.starts_with(b"PUT") {
            cov.hit(31);
        }
    } else {
        cov.hit(40);
    }
    Ok(())
}

pub fn fuzz_synthetic_bug_target(input: &[u8], cov: &mut CoverageMap) -> Result<(), &'static str> {
    cov.hit(100);
    if input.len() >= 1 && input[0] == b'M' {
        cov.hit(101);
        if input.len() >= 2 && input[1] == b'!' {
            cov.hit(102);
            if input.len() >= 3 && input[2] == 0xff {
                cov.hit(103);
                return Err("synthetic-parser-overflow");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_fuzzer_explores_frame_parser_without_crashes() {
        let seeds = vec![b"MCHI\x01\x00".to_vec(), b"SELECT *".to_vec(), b"PUT k v".to_vec()];
        let report = run_fuzzer(42, seeds, 1500, fuzz_frame_parser);
        assert!(report.bug.is_none());
        assert!(report.unique_edges >= 12);
        assert!(report.corpus_size >= 4);
    }

    #[test]
    fn fuzzer_finds_minimizes_and_replays_synthetic_bug() {
        let seeds = vec![b"M_padding_extra_bytes".to_vec()];
        let report = run_fuzzer(42, seeds, 40_000, fuzz_synthetic_bug_target);
        let artifact = report.bug.expect("fuzzer must find synthetic bug");
        assert_eq!(artifact.bug, "synthetic-parser-overflow");
        assert_eq!(artifact.minimized_input, vec![b'M', b'!', 0xff]);
        assert!(artifact.minimized_input.len() <= artifact.raw_input.len());
        assert_eq!(
            artifact.replay(fuzz_synthetic_bug_target),
            Err("synthetic-parser-overflow")
        );
        assert!(artifact.encode_replay().contains("hex=4d21ff"));
    }
}
