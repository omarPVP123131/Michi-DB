use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowError {
    WindowFull,
    NoCredits,
}

#[derive(Clone, Copy, Debug)]
pub struct FlowConfig {
    pub max_inflight_msgs: usize,
    pub max_inflight_bytes: usize,
    pub initial_credits: usize,
}

impl Default for FlowConfig {
    fn default() -> Self {
        Self {
            max_inflight_msgs: 64,
            max_inflight_bytes: 256 * 1024,
            initial_credits: 64,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlowStats {
    pub sent: u64,
    pub acked: u64,
    pub backpressure_hits: u64,
    pub inflight_msgs: usize,
    pub inflight_bytes: usize,
    pub credits: usize,
}

pub struct FlowController {
    cfg: FlowConfig,
    inflight: BTreeMap<u64, usize>,
    inflight_bytes: usize,
    credits: usize,
    sent: u64,
    acked: u64,
    backpressure_hits: u64,
}

impl FlowController {
    pub fn new(cfg: FlowConfig) -> Self {
        Self {
            cfg,
            inflight: BTreeMap::new(),
            inflight_bytes: 0,
            credits: cfg.initial_credits,
            sent: 0,
            acked: 0,
            backpressure_hits: 0,
        }
    }

    pub fn can_send(&self, payload_len: usize) -> bool {
        self.credits > 0
            && self.inflight.len() < self.cfg.max_inflight_msgs
            && self.inflight_bytes.saturating_add(payload_len) <= self.cfg.max_inflight_bytes
    }

    pub fn on_send(&mut self, seq: u64, payload_len: usize) -> Result<(), FlowError> {
        if self.credits == 0 {
            self.backpressure_hits += 1;
            return Err(FlowError::NoCredits);
        }
        if self.inflight.len() >= self.cfg.max_inflight_msgs
            || self.inflight_bytes.saturating_add(payload_len) > self.cfg.max_inflight_bytes
        {
            self.backpressure_hits += 1;
            return Err(FlowError::WindowFull);
        }
        self.credits -= 1;
        self.inflight.insert(seq, payload_len);
        self.inflight_bytes += payload_len;
        self.sent += 1;
        Ok(())
    }

    pub fn on_ack(&mut self, seq: u64) -> bool {
        match self.inflight.remove(&seq) {
            Some(len) => {
                self.inflight_bytes = self.inflight_bytes.saturating_sub(len);
                self.acked += 1;
                true
            }
            None => false,
        }
    }

    pub fn on_credit(&mut self, grant: usize) {
        self.credits = self
            .credits
            .saturating_add(grant)
            .min(self.cfg.max_inflight_msgs.saturating_mul(2));
    }

    pub fn stats(&self) -> FlowStats {
        FlowStats {
            sent: self.sent,
            acked: self.acked,
            backpressure_hits: self.backpressure_hits,
            inflight_msgs: self.inflight.len(),
            inflight_bytes: self.inflight_bytes,
            credits: self.credits,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_credits_and_window_then_resumes_on_ack() {
        let mut fc = FlowController::new(FlowConfig {
            max_inflight_msgs: 2,
            max_inflight_bytes: 100,
            initial_credits: 2,
        });
        assert!(fc.on_send(1, 40).is_ok());
        assert!(fc.on_send(2, 40).is_ok());
        assert_eq!(fc.on_send(3, 10), Err(FlowError::NoCredits));
        fc.on_credit(1);
        assert_eq!(fc.on_send(3, 10), Err(FlowError::WindowFull));
        assert!(fc.on_ack(1));
        assert!(fc.on_send(3, 10).is_ok());
        assert_eq!(fc.stats().backpressure_hits, 2);
        assert_eq!(fc.stats().acked, 1);
    }
}
