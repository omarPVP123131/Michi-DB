use michi_core::NodeId;
use michi_wal::{decode_u64, encode_u64, ReplayMode, Wal, WalError, WalOp};

use crate::config::ClusterConfig;
use crate::rpc::{EntryKind, LogEntry};

const RAFT_STATE_KEY: &[u8] = b"__raft_state";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub last_included_index: u64,
    pub last_included_term: u64,
    pub config: ClusterConfig,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PersistentState {
    pub current_term: u64,
    pub voted_for: Option<NodeId>,
    pub log: Vec<LogEntry>,
    pub snapshot: Snapshot,
}

pub trait RaftStore {
    fn load(&self) -> PersistentState;
    fn save(&mut self, state: &PersistentState) -> bool;
}

#[derive(Clone, Debug, Default)]
pub struct MemoryRaftStore {
    state: PersistentState,
    saves: u64,
}

impl MemoryRaftStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn saves(&self) -> u64 {
        self.saves
    }
}

impl RaftStore for MemoryRaftStore {
    fn load(&self) -> PersistentState {
        self.state.clone()
    }

    fn save(&mut self, state: &PersistentState) -> bool {
        self.state = state.clone();
        self.saves += 1;
        true
    }
}

fn encode_state(state: &PersistentState) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&encode_u64(state.current_term));
    match state.voted_for {
        Some(id) => {
            out.push(1);
            out.extend_from_slice(&encode_u64(id));
        }
        None => out.push(0),
    }
    out.extend_from_slice(&encode_u64(state.snapshot.last_included_index));
    out.extend_from_slice(&encode_u64(state.snapshot.last_included_term));
    let snap_cfg = state.snapshot.config.encode();
    out.extend_from_slice(&encode_u64(snap_cfg.len() as u64));
    out.extend_from_slice(&snap_cfg);
    out.extend_from_slice(&encode_u64(state.snapshot.data.len() as u64));
    out.extend_from_slice(&state.snapshot.data);
    out.extend_from_slice(&encode_u64(state.log.len() as u64));
    for entry in &state.log {
        out.extend_from_slice(&encode_u64(entry.index));
        out.extend_from_slice(&encode_u64(entry.term));
        out.push(entry.kind as u8);
        out.extend_from_slice(&encode_u64(entry.command.len() as u64));
        out.extend_from_slice(&entry.command);
    }
    out
}

fn decode_state(data: &[u8]) -> Option<PersistentState> {
    let mut pos = 0usize;
    let (current_term, u0) = decode_u64(&data[pos..]).ok()?;
    pos += u0;
    if pos >= data.len() {
        return None;
    }
    let has_vote = data[pos];
    pos += 1;
    let voted_for = match has_vote {
        0 => None,
        1 => {
            let (id, u) = decode_u64(&data[pos..]).ok()?;
            pos += u;
            Some(id)
        }
        _ => return None,
    };

    let (snap_idx, u1) = decode_u64(&data[pos..]).ok()?;
    pos += u1;
    let (snap_term, u2) = decode_u64(&data[pos..]).ok()?;
    pos += u2;
    let (cfg_len, uc) = decode_u64(&data[pos..]).ok()?;
    pos += uc;
    let cfg_len = cfg_len as usize;
    if pos + cfg_len > data.len() {
        return None;
    }
    let (snap_cfg, used_cfg) = ClusterConfig::decode(&data[pos..pos + cfg_len])?;
    if used_cfg != cfg_len {
        return None;
    }
    pos += cfg_len;

    let (snap_len, u3) = decode_u64(&data[pos..]).ok()?;
    pos += u3;
    let snap_len = snap_len as usize;
    if pos + snap_len > data.len() {
        return None;
    }
    let snap_data = data[pos..pos + snap_len].to_vec();
    pos += snap_len;

    let (log_count, u4) = decode_u64(&data[pos..]).ok()?;
    pos += u4;
    let mut log = Vec::with_capacity(log_count as usize);
    for _ in 0..log_count {
        let (index, ua) = decode_u64(&data[pos..]).ok()?;
        pos += ua;
        let (term, ub) = decode_u64(&data[pos..]).ok()?;
        pos += ub;
        if pos >= data.len() {
            return None;
        }
        let kind = EntryKind::from_u8(data[pos])?;
        pos += 1;
        let (clen, ul) = decode_u64(&data[pos..]).ok()?;
        pos += ul;
        let clen = clen as usize;
        if pos + clen > data.len() {
            return None;
        }
        let command = data[pos..pos + clen].to_vec();
        pos += clen;
        log.push(LogEntry {
            index,
            term,
            kind,
            command,
        });
    }
    if pos != data.len() {
        return None;
    }

    Some(PersistentState {
        current_term,
        voted_for,
        log,
        snapshot: Snapshot {
            last_included_index: snap_idx,
            last_included_term: snap_term,
            config: snap_cfg,
            data: snap_data,
        },
    })
}

pub struct WalRaftStore {
    wal: Wal,
    cached: PersistentState,
    saves: u64,
}

impl WalRaftStore {
    pub fn open(path: &[u8]) -> Result<Self, WalError> {
        let (wal, replay) = Wal::open(path, ReplayMode::TruncateTail)?;
        let mut cached = PersistentState::default();
        for record in replay.records {
            if let WalOp::Put { key, value } = record.op {
                if key.as_slice() == RAFT_STATE_KEY {
                    if let Some(decoded) = decode_state(&value) {
                        cached = decoded;
                    }
                }
            }
        }
        Ok(Self {
            wal,
            cached,
            saves: 0,
        })
    }

    pub fn saves(&self) -> u64 {
        self.saves
    }
}

impl RaftStore for WalRaftStore {
    fn load(&self) -> PersistentState {
        self.cached.clone()
    }

    fn save(&mut self, state: &PersistentState) -> bool {
        let payload = encode_state(state);
        match self.wal.append(WalOp::Put {
            key: RAFT_STATE_KEY.to_vec(),
            value: payload,
        }) {
            Ok(_) => {
                self.cached = state.clone();
                self.saves += 1;
                true
            }
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wal_raft_store_persists_term_vote_log_and_snapshot_across_reopen() {
        let path = format!("/tmp/michi-raft-store-{}.wal", std::process::id()).into_bytes();
        let _ = std::fs::remove_file(String::from_utf8_lossy(&path).as_ref());

        let expected = PersistentState {
            current_term: 7,
            voted_for: Some(3),
            log: vec![
                LogEntry {
                    index: 11,
                    term: 6,
                    kind: EntryKind::Normal,
                    command: b"set x=1".to_vec(),
                },
                LogEntry {
                    index: 12,
                    term: 7,
                    kind: EntryKind::Config,
                    command: ClusterConfig::simple([1, 2, 3]).encode(),
                },
            ],
            snapshot: Snapshot {
                last_included_index: 10,
                last_included_term: 5,
                config: ClusterConfig::simple([1, 2, 3]),
                data: b"snap-10".to_vec(),
            },
        };

        {
            let mut store = WalRaftStore::open(&path).unwrap();
            assert_eq!(store.load(), PersistentState::default());
            assert!(store.save(&expected));
            assert_eq!(store.saves(), 1);
        }

        {
            let reopened = WalRaftStore::open(&path).unwrap();
            assert_eq!(reopened.load(), expected);
        }

        let _ = std::fs::remove_file(String::from_utf8_lossy(&path).as_ref());
    }
}
