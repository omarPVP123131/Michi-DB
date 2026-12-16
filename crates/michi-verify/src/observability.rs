use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistogramSummary {
    pub count: usize,
    pub min: u64,
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
    pub max: u64,
}

#[derive(Default)]
pub struct MetricsRegistry {
    counters: BTreeMap<String, u64>,
    gauges: BTreeMap<String, i64>,
    histograms: BTreeMap<String, Vec<u64>>,
}

impl MetricsRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn inc_counter(&mut self, name: &str, delta: u64) {
        *self.counters.entry(name.to_string()).or_insert(0) += delta;
    }

    pub fn counter(&self, name: &str) -> u64 {
        self.counters.get(name).copied().unwrap_or(0)
    }

    pub fn set_gauge(&mut self, name: &str, value: i64) {
        self.gauges.insert(name.to_string(), value);
    }

    pub fn gauge(&self, name: &str) -> Option<i64> {
        self.gauges.get(name).copied()
    }

    pub fn record_sample(&mut self, name: &str, value: u64) {
        self.histograms
            .entry(name.to_string())
            .or_default()
            .push(value);
    }

    pub fn histogram(&self, name: &str) -> Option<HistogramSummary> {
        let samples = self.histograms.get(name)?;
        if samples.is_empty() {
            return None;
        }
        let mut sorted = samples.clone();
        sorted.sort_unstable();
        let n = sorted.len();
        let pct = |num: usize, den: usize| -> u64 {
            let idx = ((n - 1) * num) / den;
            sorted[idx]
        };
        Some(HistogramSummary {
            count: n,
            min: sorted[0],
            p50: pct(50, 100),
            p95: pct(95, 100),
            p99: pct(99, 100),
            max: sorted[n - 1],
        })
    }

    pub fn counters(&self) -> &BTreeMap<String, u64> {
        &self.counters
    }

    pub fn gauges(&self) -> &BTreeMap<String, i64> {
        &self.gauges
    }

    pub fn histogram_names(&self) -> Vec<String> {
        self.histograms.keys().cloned().collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub trace_id: u64,
    pub span_id: u64,
    pub parent_id: Option<u64>,
    pub name: String,
    pub node: String,
    pub start_us: u64,
    pub duration_us: u64,
    pub attrs: Vec<(String, String)>,
}

pub struct Tracer {
    next_span_id: u64,
    spans: Vec<Span>,
}

impl Default for Tracer {
    fn default() -> Self {
        Self::new()
    }
}

impl Tracer {
    pub fn new() -> Self {
        Self {
            next_span_id: 1,
            spans: Vec::new(),
        }
    }

    pub fn record_span(
        &mut self,
        trace_id: u64,
        parent_id: Option<u64>,
        name: &str,
        node: &str,
        start_us: u64,
        duration_us: u64,
        attrs: Vec<(&str, &str)>,
    ) -> u64 {
        let span_id = self.next_span_id;
        self.next_span_id += 1;
        self.spans.push(Span {
            trace_id,
            span_id,
            parent_id,
            name: name.to_string(),
            node: node.to_string(),
            start_us,
            duration_us,
            attrs: attrs
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        });
        span_id
    }

    pub fn spans_for_trace(&self, trace_id: u64) -> Vec<&Span> {
        self.spans
            .iter()
            .filter(|s| s.trace_id == trace_id)
            .collect()
    }

    pub fn render_trace_tree(&self, trace_id: u64) -> String {
        let trace_spans = self.spans_for_trace(trace_id);
        let mut out = String::new();
        for root in trace_spans.iter().filter(|s| s.parent_id.is_none()) {
            render_span_node(&trace_spans, root, 0, &mut out);
        }
        out
    }
}

fn render_span_node(all: &[&Span], span: &Span, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    let prefix = if depth == 0 { "●" } else { "└─" };
    let attrs: Vec<String> = span
        .attrs
        .iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect();
    let attr_str = if attrs.is_empty() {
        String::new()
    } else {
        format!(" [{}]", attrs.join(" "))
    };
    out.push_str(&format!(
        "{}{} {} @{} ({}us, span={}){}\n",
        indent, prefix, span.name, span.node, span.duration_us, span.span_id, attr_str
    ));
    for child in all.iter().filter(|s| s.parent_id == Some(span.span_id)) {
        render_span_node(all, child, depth + 1, out);
    }
}

pub fn render_ui_snapshot(metrics: &MetricsRegistry, tracer: &Tracer, trace_id: u64, seed: u64) -> String {
    let mut out = String::new();
    out.push_str("\x1b[1;36m=== MICHI DB · OBSERVABILITY SNAPSHOT ===\x1b[0m\n");
    out.push_str(&format!("seed={} trace_id={:016x}\n", seed, trace_id));
    out.push_str("\x1b[1m[Counters]\x1b[0m\n");
    for (k, v) in metrics.counters() {
        out.push_str(&format!("  {:<28} {}\n", k, v));
    }
    out.push_str("\x1b[1m[Gauges]\x1b[0m\n");
    for (k, v) in metrics.gauges() {
        out.push_str(&format!("  {:<28} {}\n", k, v));
    }
    out.push_str("\x1b[1m[Latency Histograms (us)]\x1b[0m\n");
    for name in metrics.histogram_names() {
        if let Some(h) = metrics.histogram(&name) {
            out.push_str(&format!(
                "  {:<28} n={} min={} p50={} p95={} p99={} max={}\n",
                name, h.count, h.min, h.p50, h.p95, h.p99, h.max
            ));
        }
    }
    out.push_str("\x1b[1m[Distributed Trace]\x1b[0m\n");
    out.push_str(&tracer.render_trace_tree(trace_id));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_percentiles_and_distributed_trace_tree() {
        let mut reg = MetricsRegistry::new();
        reg.inc_counter("txns.committed", 10);
        reg.inc_counter("txns.committed", 5);
        reg.set_gauge("raft.term", 3);
        for v in 1..=100u64 {
            reg.record_sample("wal.fsync_us", v * 10);
        }
        assert_eq!(reg.counter("txns.committed"), 15);
        assert_eq!(reg.gauge("raft.term"), Some(3));
        let h = reg.histogram("wal.fsync_us").unwrap();
        assert_eq!(h.count, 100);
        assert_eq!(h.min, 10);
        assert_eq!(h.p50, 500);
        assert_eq!(h.p95, 950);
        assert_eq!(h.p99, 990);
        assert_eq!(h.max, 1000);

        let mut tracer = Tracer::new();
        let tid = 0xdead_beef_0042u64;
        let root = tracer.record_span(tid, None, "txn.put", "node-1", 0, 420, vec![("key", "acct:1")]);
        let wal = tracer.record_span(tid, Some(root), "wal.group_commit", "node-1", 10, 120, vec![]);
        let _raft = tracer.record_span(tid, Some(wal), "raft.append_entries", "node-2", 40, 80, vec![("quorum", "2/3")]);
        let tree = tracer.render_trace_tree(tid);
        assert!(tree.contains("txn.put @node-1"));
        assert!(tree.contains("wal.group_commit @node-1"));
        assert!(tree.contains("raft.append_entries @node-2"));

        let snap = render_ui_snapshot(&reg, &tracer, tid, 42);
        assert!(snap.contains("OBSERVABILITY SNAPSHOT"));
        assert!(snap.contains("txns.committed"));
    }
}
