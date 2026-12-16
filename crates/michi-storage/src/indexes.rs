use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap};

use michi_rng::Pcg32;

pub struct InvertedIndex {
    postings: HashMap<String, Vec<(u64, u32)>>,
    doc_lens: HashMap<u64, u32>,
    total_len: u64,
    k1: f64,
    b: f64,
}

impl Default for InvertedIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl InvertedIndex {
    pub fn new() -> Self {
        Self {
            postings: HashMap::new(),
            doc_lens: HashMap::new(),
            total_len: 0,
            k1: 1.5,
            b: 0.75,
        }
    }

    pub fn doc_count(&self) -> usize {
        self.doc_lens.len()
    }

    pub fn term_count(&self) -> usize {
        self.postings.len()
    }

    pub fn tokenize(text: &str) -> Vec<String> {
        let mut tokens = Vec::new();
        let mut cur = String::new();
        for b in text.bytes() {
            if b.is_ascii_alphanumeric() {
                cur.push((b.to_ascii_lowercase()) as char);
            } else if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            tokens.push(cur);
        }
        tokens
    }

    pub fn insert(&mut self, doc_id: u64, text: &str) {
        let tokens = Self::tokenize(text);
        let dl = tokens.len() as u32;
        if let Some(prev) = self.doc_lens.insert(doc_id, dl) {
            self.total_len = self.total_len.saturating_sub(prev as u64);
            for list in self.postings.values_mut() {
                list.retain(|&(id, _)| id != doc_id);
            }
        }
        self.total_len += dl as u64;

        let mut tf: HashMap<String, u32> = HashMap::new();
        for tok in tokens {
            *tf.entry(tok).or_insert(0) += 1;
        }
        for (term, freq) in tf {
            self.postings.entry(term).or_default().push((doc_id, freq));
        }
    }

    pub fn search_bm25(&self, query: &str, top_k: usize) -> Vec<(u64, f64)> {
        if self.doc_lens.is_empty() || top_k == 0 {
            return Vec::new();
        }
        let n = self.doc_lens.len() as f64;
        let avgdl = (self.total_len as f64) / n.max(1.0);
        let q_terms = Self::tokenize(query);

        let mut scores: HashMap<u64, f64> = HashMap::new();
        for term in q_terms {
            if let Some(list) = self.postings.get(&term) {
                let df = list.len() as f64;
                let idf = (((n - df + 0.5) / (df + 0.5)) + 1.0).ln();
                for &(doc_id, freq) in list {
                    let dl = self.doc_lens.get(&doc_id).copied().unwrap_or(1) as f64;
                    let f = freq as f64;
                    let denom = f + self.k1 * (1.0 - self.b + self.b * (dl / avgdl.max(1e-9)));
                    let contrib = idf * (f * (self.k1 + 1.0)) / denom;
                    *scores.entry(doc_id).or_insert(0.0) += contrib;
                }
            }
        }

        let mut ranked: Vec<(u64, f64)> = scores.into_iter().collect();
        ranked.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        ranked.truncate(top_k);
        ranked
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl BBox {
    pub fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Self {
            min_x: min_x.min(max_x),
            min_y: min_y.min(max_y),
            max_x: min_x.max(max_x),
            max_y: min_y.max(max_y),
        }
    }

    pub fn point(x: f64, y: f64) -> Self {
        Self {
            min_x: x,
            min_y: y,
            max_x: x,
            max_y: y,
        }
    }

    pub fn intersects(&self, other: &BBox) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_y <= other.max_y
            && self.max_y >= other.min_y
    }

    pub fn area(&self) -> f64 {
        (self.max_x - self.min_x).max(0.0) * (self.max_y - self.min_y).max(0.0)
    }

    pub fn union(&self, other: &BBox) -> BBox {
        BBox {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
        }
    }

    pub fn enlargement(&self, other: &BBox) -> f64 {
        self.union(other).area() - self.area()
    }
}

const RTREE_MAX_ENTRIES: usize = 8;
const RTREE_MIN_ENTRIES: usize = 3;

#[derive(Clone, Debug)]
struct LeafEntry {
    id: u64,
    bbox: BBox,
}

#[derive(Clone, Debug)]
enum RNode {
    Leaf(Vec<LeafEntry>),
    Internal(Vec<(BBox, RNode)>),
}

impl RNode {
    fn mbr(&self) -> BBox {
        match self {
            RNode::Leaf(entries) => {
                let mut b = entries[0].bbox;
                for e in &entries[1..] {
                    b = b.union(&e.bbox);
                }
                b
            }
            RNode::Internal(children) => {
                let mut b = children[0].0;
                for c in &children[1..] {
                    b = b.union(&c.0);
                }
                b
            }
        }
    }

    fn insert(&mut self, entry: LeafEntry) -> Option<RNode> {
        match self {
            RNode::Leaf(entries) => {
                entries.push(entry);
                if entries.len() > RTREE_MAX_ENTRIES {
                    Some(split_leaf(entries))
                } else {
                    None
                }
            }
            RNode::Internal(children) => {
                let mut best_idx = 0usize;
                let mut best_enl = f64::INFINITY;
                let mut best_area = f64::INFINITY;
                for (i, (mbr, _)) in children.iter().enumerate() {
                    let enl = mbr.enlargement(&entry.bbox);
                    let area = mbr.area();
                    if enl < best_enl || (enl == best_enl && area < best_area) {
                        best_enl = enl;
                        best_area = area;
                        best_idx = i;
                    }
                }
                let split = children[best_idx].1.insert(entry);
                children[best_idx].0 = children[best_idx].1.mbr();
                if let Some(sibling) = split {
                    let sib_mbr = sibling.mbr();
                    children.push((sib_mbr, sibling));
                    if children.len() > RTREE_MAX_ENTRIES {
                        return Some(split_internal(children));
                    }
                }
                None
            }
        }
    }

    fn query(&self, target: &BBox, out: &mut Vec<u64>) {
        match self {
            RNode::Leaf(entries) => {
                for e in entries {
                    if e.bbox.intersects(target) {
                        out.push(e.id);
                    }
                }
            }
            RNode::Internal(children) => {
                for (mbr, child) in children {
                    if mbr.intersects(target) {
                        child.query(target, out);
                    }
                }
            }
        }
    }
}

fn pick_seeds(boxes: &[BBox]) -> (usize, usize) {
    let mut best = (0usize, 1usize);
    let mut max_waste = f64::NEG_INFINITY;
    for i in 0..boxes.len() {
        for j in (i + 1)..boxes.len() {
            let waste = boxes[i].union(&boxes[j]).area() - boxes[i].area() - boxes[j].area();
            if waste > max_waste {
                max_waste = waste;
                best = (i, j);
            }
        }
    }
    best
}

fn split_leaf(entries: &mut Vec<LeafEntry>) -> RNode {
    let mut all = std::mem::take(entries);
    let boxes: Vec<BBox> = all.iter().map(|e| e.bbox).collect();
    let (s1, s2) = pick_seeds(&boxes);
    let (hi, lo) = if s1 > s2 { (s1, s2) } else { (s2, s1) };
    let e2 = all.remove(hi);
    let e1 = all.remove(lo);

    let mut g1 = vec![e1];
    let mut g2 = vec![e2];
    let mut b1 = g1[0].bbox;
    let mut b2 = g2[0].bbox;

    while !all.is_empty() {
        let rem = all.len();
        if g1.len() + rem == RTREE_MIN_ENTRIES {
            g1.extend(all.drain(..));
            break;
        }
        if g2.len() + rem == RTREE_MIN_ENTRIES {
            g2.extend(all.drain(..));
            break;
        }
        let mut chosen = 0usize;
        let mut max_diff = -1.0f64;
        for (i, e) in all.iter().enumerate() {
            let d1 = b1.enlargement(&e.bbox);
            let d2 = b2.enlargement(&e.bbox);
            let diff = (d1 - d2).abs();
            if diff > max_diff {
                max_diff = diff;
                chosen = i;
            }
        }
        let item = all.remove(chosen);
        let d1 = b1.enlargement(&item.bbox);
        let d2 = b2.enlargement(&item.bbox);
        let go_g1 = if d1 < d2 {
            true
        } else if d2 < d1 {
            false
        } else if b1.area() < b2.area() {
            true
        } else if b2.area() < b1.area() {
            false
        } else {
            g1.len() <= g2.len()
        };
        if go_g1 {
            b1 = b1.union(&item.bbox);
            g1.push(item);
        } else {
            b2 = b2.union(&item.bbox);
            g2.push(item);
        }
    }

    *entries = g1;
    RNode::Leaf(g2)
}

fn split_internal(children: &mut Vec<(BBox, RNode)>) -> RNode {
    let mut all = std::mem::take(children);
    let boxes: Vec<BBox> = all.iter().map(|c| c.0).collect();
    let (s1, s2) = pick_seeds(&boxes);
    let (hi, lo) = if s1 > s2 { (s1, s2) } else { (s2, s1) };
    let c2 = all.remove(hi);
    let c1 = all.remove(lo);

    let mut g1 = vec![c1];
    let mut g2 = vec![c2];
    let mut b1 = g1[0].0;
    let mut b2 = g2[0].0;

    while !all.is_empty() {
        let rem = all.len();
        if g1.len() + rem == RTREE_MIN_ENTRIES {
            g1.extend(all.drain(..));
            break;
        }
        if g2.len() + rem == RTREE_MIN_ENTRIES {
            g2.extend(all.drain(..));
            break;
        }
        let mut chosen = 0usize;
        let mut max_diff = -1.0f64;
        for (i, c) in all.iter().enumerate() {
            let d1 = b1.enlargement(&c.0);
            let d2 = b2.enlargement(&c.0);
            let diff = (d1 - d2).abs();
            if diff > max_diff {
                max_diff = diff;
                chosen = i;
            }
        }
        let item = all.remove(chosen);
        let d1 = b1.enlargement(&item.0);
        let d2 = b2.enlargement(&item.0);
        let go_g1 = if d1 < d2 {
            true
        } else if d2 < d1 {
            false
        } else if b1.area() < b2.area() {
            true
        } else if b2.area() < b1.area() {
            false
        } else {
            g1.len() <= g2.len()
        };
        if go_g1 {
            b1 = b1.union(&item.0);
            g1.push(item);
        } else {
            b2 = b2.union(&item.0);
            g2.push(item);
        }
    }

    *children = g1;
    RNode::Internal(g2)
}

pub struct RTree2D {
    root: Option<RNode>,
    len: usize,
}

impl Default for RTree2D {
    fn default() -> Self {
        Self::new()
    }
}

impl RTree2D {
    pub fn new() -> Self {
        Self { root: None, len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn insert(&mut self, id: u64, bbox: BBox) {
        let entry = LeafEntry { id, bbox };
        self.len += 1;
        match &mut self.root {
            None => {
                self.root = Some(RNode::Leaf(vec![entry]));
            }
            Some(node) => {
                if let Some(sibling) = node.insert(entry) {
                    let old_root = self.root.take().unwrap();
                    let m1 = old_root.mbr();
                    let m2 = sibling.mbr();
                    self.root = Some(RNode::Internal(vec![(m1, old_root), (m2, sibling)]));
                }
            }
        }
    }

    pub fn insert_point(&mut self, id: u64, x: f64, y: f64) {
        self.insert(id, BBox::point(x, y));
    }

    pub fn query_bbox(&self, min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Vec<u64> {
        let target = BBox::new(min_x, min_y, max_x, max_y);
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.query(&target, &mut out);
        }
        out.sort_unstable();
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    L2,
    Cosine,
}

#[derive(Clone, Copy, Debug)]
struct OrdF32(f32);

impl PartialEq for OrdF32 {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for OrdF32 {}

impl PartialOrd for OrdF32 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OrdF32 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.partial_cmp(&other.0).unwrap_or(Ordering::Equal)
    }
}

struct HnswNode {
    id: u64,
    vec: Vec<f32>,
    layers: Vec<Vec<usize>>,
}

pub struct HnswIndex {
    dim: usize,
    m: usize,
    m_max0: usize,
    ef_construction: usize,
    ml: f64,
    metric: Metric,
    nodes: Vec<HnswNode>,
    entry_point: Option<usize>,
    max_level: usize,
    rng: Pcg32,
}

impl HnswIndex {
    pub fn new(dim: usize, m: usize, ef_construction: usize, metric: Metric, seed: u64) -> Self {
        let m = m.max(2);
        Self {
            dim,
            m,
            m_max0: m * 2,
            ef_construction: ef_construction.max(m),
            ml: 1.0 / (m as f64).ln(),
            metric,
            nodes: Vec::new(),
            entry_point: None,
            max_level: 0,
            rng: Pcg32::new(seed, 1),
        }
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn max_level(&self) -> usize {
        self.max_level
    }

    pub fn distance(&self, a: &[f32], b: &[f32]) -> f32 {
        match self.metric {
            Metric::L2 => {
                let mut sum = 0.0f32;
                for (&x, &y) in a.iter().zip(b.iter()) {
                    let d = x - y;
                    sum += d * d;
                }
                sum.sqrt()
            }
            Metric::Cosine => {
                let mut dot = 0.0f32;
                let mut na = 0.0f32;
                let mut nb = 0.0f32;
                for (&x, &y) in a.iter().zip(b.iter()) {
                    dot += x * y;
                    na += x * x;
                    nb += y * y;
                }
                let denom = na.sqrt() * nb.sqrt();
                if denom <= 1e-12 {
                    1.0
                } else {
                    1.0 - (dot / denom).clamp(-1.0, 1.0)
                }
            }
        }
    }

    fn random_level(&mut self) -> usize {
        let u = ((self.rng.next_u32() as f64) + 1.0) / ((u32::MAX as f64) + 2.0);
        ((-u.ln() * self.ml).floor() as usize).min(16)
    }

    fn greedy_layer(&self, query: &[f32], mut curr: usize, level: usize) -> usize {
        let mut curr_dist = self.distance(query, &self.nodes[curr].vec);
        loop {
            let mut improved = false;
            for &nb in &self.nodes[curr].layers[level] {
                let d = self.distance(query, &self.nodes[nb].vec);
                if d < curr_dist {
                    curr_dist = d;
                    curr = nb;
                    improved = true;
                }
            }
            if !improved {
                return curr;
            }
        }
    }

    fn search_layer(&self, query: &[f32], entry: usize, ef: usize, level: usize) -> Vec<(f32, usize)> {
        let mut visited = vec![false; self.nodes.len()];
        visited[entry] = true;
        let entry_dist = self.distance(query, &self.nodes[entry].vec);

        let mut candidates: BinaryHeap<(Reverse<OrdF32>, usize)> = BinaryHeap::new();
        let mut results: BinaryHeap<(OrdF32, usize)> = BinaryHeap::new();
        candidates.push((Reverse(OrdF32(entry_dist)), entry));
        results.push((OrdF32(entry_dist), entry));

        while let Some((Reverse(c_dist), c_idx)) = candidates.pop() {
            if let Some(&(worst_dist, _)) = results.peek() {
                if results.len() >= ef && c_dist > worst_dist {
                    break;
                }
            }
            for &nb in &self.nodes[c_idx].layers[level] {
                if visited[nb] {
                    continue;
                }
                visited[nb] = true;
                let d = self.distance(query, &self.nodes[nb].vec);
                let should_add = results.len() < ef
                    || results.peek().map(|&(w, _)| OrdF32(d) < w).unwrap_or(true);
                if should_add {
                    candidates.push((Reverse(OrdF32(d)), nb));
                    results.push((OrdF32(d), nb));
                    if results.len() > ef {
                        results.pop();
                    }
                }
            }
        }

        let mut out: Vec<(f32, usize)> = results.into_iter().map(|(d, i)| (d.0, i)).collect();
        out.sort_by(|a, b| OrdF32(a.0).cmp(&OrdF32(b.0)).then_with(|| a.1.cmp(&b.1)));
        out
    }

    pub fn insert(&mut self, id: u64, vec: Vec<f32>) -> Result<(), &'static str> {
        if vec.len() != self.dim {
            return Err("vector dimension mismatch");
        }
        let level = self.random_level();
        let new_idx = self.nodes.len();
        self.nodes.push(HnswNode {
            id,
            vec,
            layers: vec![Vec::new(); level + 1],
        });

        let mut ep = match self.entry_point {
            Some(ep) => ep,
            None => {
                self.entry_point = Some(new_idx);
                self.max_level = level;
                return Ok(());
            }
        };

        let query = self.nodes[new_idx].vec.clone();
        if self.max_level > level {
            for lc in ((level + 1)..=self.max_level).rev() {
                ep = self.greedy_layer(&query, ep, lc);
            }
        }

        let top = level.min(self.max_level);
        for lc in (0..=top).rev() {
            let candidates = self.search_layer(&query, ep, self.ef_construction, lc);
            let m_max = if lc == 0 { self.m_max0 } else { self.m };
            let selected: Vec<usize> = candidates
                .iter()
                .filter(|&&(_, idx)| idx != new_idx)
                .take(m_max)
                .map(|&(_, idx)| idx)
                .collect();

            self.nodes[new_idx].layers[lc] = selected.clone();

            for &nb in &selected {
                if !self.nodes[nb].layers[lc].contains(&new_idx) {
                    self.nodes[nb].layers[lc].push(new_idx);
                }
                if self.nodes[nb].layers[lc].len() > m_max {
                    let nb_vec = self.nodes[nb].vec.clone();
                    let mut scored: Vec<(f32, usize)> = self.nodes[nb].layers[lc]
                        .iter()
                        .map(|&other| (self.distance(&nb_vec, &self.nodes[other].vec), other))
                        .collect();
                    scored.sort_by(|a, b| OrdF32(a.0).cmp(&OrdF32(b.0)).then_with(|| a.1.cmp(&b.1)));
                    scored.truncate(m_max);
                    self.nodes[nb].layers[lc] = scored.into_iter().map(|(_, i)| i).collect();
                }
            }

            if let Some(&(_, best)) = candidates.first() {
                ep = best;
            }
        }

        if level > self.max_level {
            self.max_level = level;
            self.entry_point = Some(new_idx);
        }
        Ok(())
    }

    pub fn search_knn(&self, query: &[f32], k: usize, ef: usize) -> Vec<(u64, f32)> {
        if query.len() != self.dim || k == 0 {
            return Vec::new();
        }
        let mut ep = match self.entry_point {
            Some(ep) => ep,
            None => return Vec::new(),
        };
        for lc in (1..=self.max_level).rev() {
            ep = self.greedy_layer(query, ep, lc);
        }
        let found = self.search_layer(query, ep, ef.max(k), 0);
        found
            .into_iter()
            .take(k)
            .map(|(d, idx)| (self.nodes[idx].id, d))
            .collect()
    }

    pub fn brute_force_knn(&self, query: &[f32], k: usize) -> Vec<(u64, f32)> {
        let mut all: Vec<(u64, f32)> = self
            .nodes
            .iter()
            .map(|n| (n.id, self.distance(query, &n.vec)))
            .collect();
        all.sort_by(|a, b| OrdF32(a.1).cmp(&OrdF32(b.1)).then_with(|| a.0.cmp(&b.0)));
        all.truncate(k);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverted_index_bm25_ranks_by_relevance() {
        let mut idx = InvertedIndex::new();
        idx.insert(1, "distributed database raft consensus linearizability");
        idx.insert(2, "raft consensus raft leader election raft log replication");
        idx.insert(3, "columnar storage compression elias fano dictionary");
        idx.insert(4, "raft consensus with snapshot isolation and mvcc");

        let hits = idx.search_bm25("raft consensus", 3);
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].0, 2);
        assert!(hits[0].1 >= hits[1].1);
        assert!(hits.iter().all(|&(id, _)| id != 3));
    }

    #[test]
    fn rtree_matches_brute_force_on_500_points() {
        let mut rng = Pcg32::new(42, 1);
        let mut tree = RTree2D::new();
        let mut pts = Vec::with_capacity(500);
        for id in 0..500u64 {
            let x = (rng.next_u32() % 10_000) as f64 / 100.0;
            let y = (rng.next_u32() % 10_000) as f64 / 100.0;
            pts.push((id, x, y));
            tree.insert_point(id, x, y);
        }
        assert_eq!(tree.len(), 500);

        for _ in 0..40 {
            let x1 = (rng.next_u32() % 10_000) as f64 / 100.0;
            let x2 = (rng.next_u32() % 10_000) as f64 / 100.0;
            let y1 = (rng.next_u32() % 10_000) as f64 / 100.0;
            let y2 = (rng.next_u32() % 10_000) as f64 / 100.0;
            let min_x = x1.min(x2);
            let max_x = x1.max(x2);
            let min_y = y1.min(y2);
            let max_y = y1.max(y2);

            let got = tree.query_bbox(min_x, min_y, max_x, max_y);
            let mut expected: Vec<u64> = pts
                .iter()
                .filter(|&&(_, x, y)| x >= min_x && x <= max_x && y >= min_y && y <= max_y)
                .map(|&(id, _, _)| id)
                .collect();
            expected.sort_unstable();
            assert_eq!(got, expected);
        }
    }

    #[test]
    fn hnsw_recall_at_5_above_90_percent_on_300_vectors() {
        let mut rng = Pcg32::new(77, 1);
        let dim = 16usize;
        let mut hnsw = HnswIndex::new(dim, 16, 64, Metric::L2, 77);
        let gen_vec = |r: &mut Pcg32| -> Vec<f32> {
            (0..dim)
                .map(|_| ((r.next_u32() % 2000) as f32 / 1000.0) - 1.0)
                .collect()
        };
        for id in 0..300u64 {
            let v = gen_vec(&mut rng);
            hnsw.insert(id, v).unwrap();
        }
        assert_eq!(hnsw.len(), 300);

        let k = 5usize;
        let queries = 40usize;
        let mut hits = 0usize;
        for _ in 0..queries {
            let q = gen_vec(&mut rng);
            let approx = hnsw.search_knn(&q, k, 48);
            let exact = hnsw.brute_force_knn(&q, k);
            for (aid, _) in &approx {
                if exact.iter().any(|(eid, _)| eid == aid) {
                    hits += 1;
                }
            }
        }
        let recall = (hits as f64) / ((queries * k) as f64);
        assert!(recall >= 0.90, "expected recall@5 >= 0.90, got {:.3}", recall);

        let mut cos = HnswIndex::new(dim, 16, 64, Metric::Cosine, 88);
        for id in 0..100u64 {
            cos.insert(id, gen_vec(&mut rng)).unwrap();
        }
        let q = gen_vec(&mut rng);
        let approx = cos.search_knn(&q, 5, 48);
        let exact = cos.brute_force_knn(&q, 5);
        let matched = approx
            .iter()
            .filter(|(a, _)| exact.iter().any(|(e, _)| e == a))
            .count();
        assert!(matched >= 4);
    }
}
