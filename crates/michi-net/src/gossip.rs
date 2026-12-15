use std::collections::BTreeMap;

use michi_core::NodeId;
use michi_wal::{decode_u64, encode_u64};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PeerState {
    Alive = 1,
    Suspect = 2,
    Dead = 3,
}

impl PeerState {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(PeerState::Alive),
            2 => Some(PeerState::Suspect),
            3 => Some(PeerState::Dead),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerEntry {
    pub id: NodeId,
    pub addr: String,
    pub state: PeerState,
    pub incarnation: u64,
}

#[derive(Clone, Debug)]
pub struct GossipNode {
    self_id: NodeId,
    self_addr: String,
    incarnation: u64,
    peers: BTreeMap<NodeId, PeerEntry>,
}

impl GossipNode {
    pub fn new(self_id: NodeId, self_addr: String) -> Self {
        let mut peers = BTreeMap::new();
        peers.insert(
            self_id,
            PeerEntry {
                id: self_id,
                addr: self_addr.clone(),
                state: PeerState::Alive,
                incarnation: 1,
            },
        );
        Self {
            self_id,
            self_addr,
            incarnation: 1,
            peers,
        }
    }

    pub fn add_seed(&mut self, id: NodeId, addr: String) {
        self.peers.entry(id).or_insert(PeerEntry {
            id,
            addr,
            state: PeerState::Alive,
            incarnation: 0,
        });
    }

    pub fn mark_suspect(&mut self, id: NodeId) {
        if id == self.self_id {
            return;
        }
        if let Some(entry) = self.peers.get_mut(&id) {
            if entry.state == PeerState::Alive {
                entry.state = PeerState::Suspect;
            }
        }
    }

    pub fn mark_dead(&mut self, id: NodeId) {
        if id == self.self_id {
            return;
        }
        if let Some(entry) = self.peers.get_mut(&id) {
            entry.state = PeerState::Dead;
        }
    }

    pub fn peers(&self) -> &BTreeMap<NodeId, PeerEntry> {
        &self.peers
    }

    pub fn alive_ids(&self) -> Vec<NodeId> {
        self.peers
            .values()
            .filter(|e| e.state == PeerState::Alive)
            .map(|e| e.id)
            .collect()
    }

    pub fn incarnation(&self) -> u64 {
        self.incarnation
    }

    pub fn encode_digest(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&encode_u64(self.peers.len() as u64));
        for entry in self.peers.values() {
            out.extend_from_slice(&encode_u64(entry.id));
            out.push(entry.state as u8);
            out.extend_from_slice(&encode_u64(entry.incarnation));
            out.extend_from_slice(&encode_u64(entry.addr.len() as u64));
            out.extend_from_slice(entry.addr.as_bytes());
        }
        out
    }

    pub fn decode_digest(data: &[u8]) -> Option<Vec<PeerEntry>> {
        let mut pos = 0usize;
        let (count, u0) = decode_u64(&data[pos..]).ok()?;
        pos += u0;
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let (id, u1) = decode_u64(&data[pos..]).ok()?;
            pos += u1;
            if pos >= data.len() {
                return None;
            }
            let state = PeerState::from_u8(data[pos])?;
            pos += 1;
            let (incarnation, u2) = decode_u64(&data[pos..]).ok()?;
            pos += u2;
            let (alen, u3) = decode_u64(&data[pos..]).ok()?;
            pos += u3;
            let alen = alen as usize;
            if pos + alen > data.len() {
                return None;
            }
            let addr = String::from_utf8(data[pos..pos + alen].to_vec()).ok()?;
            pos += alen;
            entries.push(PeerEntry {
                id,
                addr,
                state,
                incarnation,
            });
        }
        if pos != data.len() {
            return None;
        }
        Some(entries)
    }

    pub fn merge_digest(&mut self, incoming: &[PeerEntry]) -> bool {
        let mut changed = false;
        for rumor in incoming {
            if rumor.id == self.self_id {
                if rumor.state != PeerState::Alive && rumor.incarnation >= self.incarnation {
                    self.incarnation = rumor.incarnation + 1;
                    self.peers.insert(
                        self.self_id,
                        PeerEntry {
                            id: self.self_id,
                            addr: self.self_addr.clone(),
                            state: PeerState::Alive,
                            incarnation: self.incarnation,
                        },
                    );
                    changed = true;
                }
                continue;
            }

            let replace = match self.peers.get(&rumor.id) {
                None => true,
                Some(existing) => {
                    rumor.incarnation > existing.incarnation
                        || (rumor.incarnation == existing.incarnation
                            && rumor.state > existing.state)
                }
            };
            if replace {
                self.peers.insert(rumor.id, rumor.clone());
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gossip_converges_from_single_seed_and_refutes_false_suspect() {
        let mut nodes: Vec<GossipNode> = (1..=5u64)
            .map(|id| GossipNode::new(id, format!("127.0.0.1:{}", 7000 + id)))
            .collect();
        for n in nodes.iter_mut().skip(1) {
            n.add_seed(1, "127.0.0.1:7001".to_string());
        }

        for _ in 0..4 {
            let digests: Vec<Vec<u8>> = nodes.iter().map(|n| n.encode_digest()).collect();
            for i in 0..nodes.len() {
                let next = (i + 1) % nodes.len();
                let parsed = GossipNode::decode_digest(&digests[i]).unwrap();
                nodes[next].merge_digest(&parsed);
                let seed_parsed = GossipNode::decode_digest(&digests[0]).unwrap();
                nodes[i].merge_digest(&seed_parsed);
                let back = GossipNode::decode_digest(&nodes[i].encode_digest()).unwrap();
                nodes[0].merge_digest(&back);
            }
        }

        for n in &nodes {
            assert_eq!(n.alive_ids(), vec![1, 2, 3, 4, 5]);
        }

        nodes[1].mark_suspect(3);
        let rumor = GossipNode::decode_digest(&nodes[1].encode_digest()).unwrap();
        assert!(nodes[2].merge_digest(&rumor));
        assert_eq!(nodes[2].incarnation(), 2);
        let refutation = GossipNode::decode_digest(&nodes[2].encode_digest()).unwrap();
        nodes[1].merge_digest(&refutation);
        assert_eq!(nodes[1].peers()[&3].state, PeerState::Alive);
        assert_eq!(nodes[1].peers()[&3].incarnation, 2);
    }
}
