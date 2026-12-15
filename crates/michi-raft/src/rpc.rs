use michi_core::NodeId;
use michi_wal::{decode_u64, encode_u64};

use crate::config::ClusterConfig;

const TAG_REQUEST_VOTE: u8 = 1;
const TAG_REQUEST_VOTE_RESP: u8 = 2;
const TAG_APPEND_ENTRIES: u8 = 3;
const TAG_APPEND_ENTRIES_RESP: u8 = 4;
const TAG_INSTALL_SNAPSHOT: u8 = 5;
const TAG_INSTALL_SNAPSHOT_RESP: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Normal = 0,
    Config = 1,
}

impl EntryKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(EntryKind::Normal),
            1 => Some(EntryKind::Config),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub index: u64,
    pub term: u64,
    pub kind: EntryKind,
    pub command: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RaftRpc {
    RequestVote {
        term: u64,
        candidate_id: NodeId,
        last_log_index: u64,
        last_log_term: u64,
    },
    RequestVoteResp {
        term: u64,
        vote_granted: bool,
    },
    AppendEntries {
        term: u64,
        leader_id: NodeId,
        prev_log_index: u64,
        prev_log_term: u64,
        leader_commit: u64,
        round: u64,
        entries: Vec<LogEntry>,
    },
    AppendEntriesResp {
        term: u64,
        success: bool,
        match_index: u64,
        conflict_index: u64,
        round: u64,
    },
    InstallSnapshot {
        term: u64,
        leader_id: NodeId,
        last_included_index: u64,
        last_included_term: u64,
        config: ClusterConfig,
        data: Vec<u8>,
    },
    InstallSnapshotResp {
        term: u64,
        last_included_index: u64,
    },
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&encode_u64(bytes.len() as u64));
    out.extend_from_slice(bytes);
}

fn take_u64(data: &[u8], pos: &mut usize) -> Option<u64> {
    let (v, used) = decode_u64(&data[*pos..]).ok()?;
    *pos += used;
    Some(v)
}

fn take_u8(data: &[u8], pos: &mut usize) -> Option<u8> {
    if *pos >= data.len() {
        return None;
    }
    let v = data[*pos];
    *pos += 1;
    Some(v)
}

fn take_bytes(data: &[u8], pos: &mut usize) -> Option<Vec<u8>> {
    let len = take_u64(data, pos)? as usize;
    if pos.checked_add(len)? > data.len() {
        return None;
    }
    let out = data[*pos..*pos + len].to_vec();
    *pos += len;
    Some(out)
}

impl RaftRpc {
    pub fn term(&self) -> u64 {
        match self {
            RaftRpc::RequestVote { term, .. }
            | RaftRpc::RequestVoteResp { term, .. }
            | RaftRpc::AppendEntries { term, .. }
            | RaftRpc::AppendEntriesResp { term, .. }
            | RaftRpc::InstallSnapshot { term, .. }
            | RaftRpc::InstallSnapshotResp { term, .. } => *term,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            RaftRpc::RequestVote {
                term,
                candidate_id,
                last_log_index,
                last_log_term,
            } => {
                out.push(TAG_REQUEST_VOTE);
                out.extend_from_slice(&encode_u64(*term));
                out.extend_from_slice(&encode_u64(*candidate_id));
                out.extend_from_slice(&encode_u64(*last_log_index));
                out.extend_from_slice(&encode_u64(*last_log_term));
            }
            RaftRpc::RequestVoteResp { term, vote_granted } => {
                out.push(TAG_REQUEST_VOTE_RESP);
                out.extend_from_slice(&encode_u64(*term));
                out.push(if *vote_granted { 1 } else { 0 });
            }
            RaftRpc::AppendEntries {
                term,
                leader_id,
                prev_log_index,
                prev_log_term,
                leader_commit,
                round,
                entries,
            } => {
                out.push(TAG_APPEND_ENTRIES);
                out.extend_from_slice(&encode_u64(*term));
                out.extend_from_slice(&encode_u64(*leader_id));
                out.extend_from_slice(&encode_u64(*prev_log_index));
                out.extend_from_slice(&encode_u64(*prev_log_term));
                out.extend_from_slice(&encode_u64(*leader_commit));
                out.extend_from_slice(&encode_u64(*round));
                out.extend_from_slice(&encode_u64(entries.len() as u64));
                for e in entries {
                    out.extend_from_slice(&encode_u64(e.index));
                    out.extend_from_slice(&encode_u64(e.term));
                    out.push(e.kind as u8);
                    push_bytes(&mut out, &e.command);
                }
            }
            RaftRpc::AppendEntriesResp {
                term,
                success,
                match_index,
                conflict_index,
                round,
            } => {
                out.push(TAG_APPEND_ENTRIES_RESP);
                out.extend_from_slice(&encode_u64(*term));
                out.push(if *success { 1 } else { 0 });
                out.extend_from_slice(&encode_u64(*match_index));
                out.extend_from_slice(&encode_u64(*conflict_index));
                out.extend_from_slice(&encode_u64(*round));
            }
            RaftRpc::InstallSnapshot {
                term,
                leader_id,
                last_included_index,
                last_included_term,
                config,
                data,
            } => {
                out.push(TAG_INSTALL_SNAPSHOT);
                out.extend_from_slice(&encode_u64(*term));
                out.extend_from_slice(&encode_u64(*leader_id));
                out.extend_from_slice(&encode_u64(*last_included_index));
                out.extend_from_slice(&encode_u64(*last_included_term));
                let cfg_bytes = config.encode();
                push_bytes(&mut out, &cfg_bytes);
                push_bytes(&mut out, data);
            }
            RaftRpc::InstallSnapshotResp {
                term,
                last_included_index,
            } => {
                out.push(TAG_INSTALL_SNAPSHOT_RESP);
                out.extend_from_slice(&encode_u64(*term));
                out.extend_from_slice(&encode_u64(*last_included_index));
            }
        }
        out
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut pos = 0usize;
        let tag = take_u8(data, &mut pos)?;
        let rpc = match tag {
            TAG_REQUEST_VOTE => RaftRpc::RequestVote {
                term: take_u64(data, &mut pos)?,
                candidate_id: take_u64(data, &mut pos)?,
                last_log_index: take_u64(data, &mut pos)?,
                last_log_term: take_u64(data, &mut pos)?,
            },
            TAG_REQUEST_VOTE_RESP => RaftRpc::RequestVoteResp {
                term: take_u64(data, &mut pos)?,
                vote_granted: take_u8(data, &mut pos)? != 0,
            },
            TAG_APPEND_ENTRIES => {
                let term = take_u64(data, &mut pos)?;
                let leader_id = take_u64(data, &mut pos)?;
                let prev_log_index = take_u64(data, &mut pos)?;
                let prev_log_term = take_u64(data, &mut pos)?;
                let leader_commit = take_u64(data, &mut pos)?;
                let round = take_u64(data, &mut pos)?;
                let count = take_u64(data, &mut pos)? as usize;
                let mut entries = Vec::with_capacity(count);
                for _ in 0..count {
                    let index = take_u64(data, &mut pos)?;
                    let eterm = take_u64(data, &mut pos)?;
                    let kind = EntryKind::from_u8(take_u8(data, &mut pos)?)?;
                    let command = take_bytes(data, &mut pos)?;
                    entries.push(LogEntry {
                        index,
                        term: eterm,
                        kind,
                        command,
                    });
                }
                RaftRpc::AppendEntries {
                    term,
                    leader_id,
                    prev_log_index,
                    prev_log_term,
                    leader_commit,
                    round,
                    entries,
                }
            }
            TAG_APPEND_ENTRIES_RESP => RaftRpc::AppendEntriesResp {
                term: take_u64(data, &mut pos)?,
                success: take_u8(data, &mut pos)? != 0,
                match_index: take_u64(data, &mut pos)?,
                conflict_index: take_u64(data, &mut pos)?,
                round: take_u64(data, &mut pos)?,
            },
            TAG_INSTALL_SNAPSHOT => {
                let term = take_u64(data, &mut pos)?;
                let leader_id = take_u64(data, &mut pos)?;
                let last_included_index = take_u64(data, &mut pos)?;
                let last_included_term = take_u64(data, &mut pos)?;
                let cfg_bytes = take_bytes(data, &mut pos)?;
                let (config, used) = ClusterConfig::decode(&cfg_bytes)?;
                if used != cfg_bytes.len() {
                    return None;
                }
                let snap_data = take_bytes(data, &mut pos)?;
                RaftRpc::InstallSnapshot {
                    term,
                    leader_id,
                    last_included_index,
                    last_included_term,
                    config,
                    data: snap_data,
                }
            }
            TAG_INSTALL_SNAPSHOT_RESP => RaftRpc::InstallSnapshotResp {
                term: take_u64(data, &mut pos)?,
                last_included_index: take_u64(data, &mut pos)?,
            },
            _ => return None,
        };
        if pos != data.len() {
            return None;
        }
        Some(rpc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_six_rpcs_roundtrip_cleanly() {
        let samples = vec![
            RaftRpc::RequestVote {
                term: 3,
                candidate_id: 2,
                last_log_index: 10,
                last_log_term: 2,
            },
            RaftRpc::RequestVoteResp {
                term: 3,
                vote_granted: true,
            },
            RaftRpc::AppendEntries {
                term: 4,
                leader_id: 1,
                prev_log_index: 10,
                prev_log_term: 3,
                leader_commit: 9,
                round: 12,
                entries: vec![
                    LogEntry {
                        index: 11,
                        term: 4,
                        kind: EntryKind::Normal,
                        command: b"put k v".to_vec(),
                    },
                    LogEntry {
                        index: 12,
                        term: 4,
                        kind: EntryKind::Config,
                        command: ClusterConfig::simple([1, 2, 3]).encode(),
                    },
                ],
            },
            RaftRpc::AppendEntriesResp {
                term: 4,
                success: false,
                match_index: 8,
                conflict_index: 9,
                round: 12,
            },
            RaftRpc::InstallSnapshot {
                term: 5,
                leader_id: 1,
                last_included_index: 50,
                last_included_term: 4,
                config: ClusterConfig::simple([1, 2, 3]),
                data: b"snap-state".to_vec(),
            },
            RaftRpc::InstallSnapshotResp {
                term: 5,
                last_included_index: 50,
            },
        ];

        for rpc in samples {
            let encoded = rpc.encode();
            assert_eq!(RaftRpc::decode(&encoded), Some(rpc));
            assert!(RaftRpc::decode(&encoded[..encoded.len() - 1]).is_none());
        }
    }
}
