use michi_core::NodeId;
use michi_wal::crc32c;

pub const WIRE_MAGIC: [u8; 4] = *b"MNET";
pub const WIRE_VERSION: u8 = 1;
pub const WIRE_HEADER_LEN: usize = 40;
pub const WIRE_TRAILER_LEN: usize = 4;
pub const MAX_PAYLOAD_LEN: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgKind {
    Ping = 1,
    Pong = 2,
    Data = 3,
    Ack = 4,
    Credit = 5,
    Raft = 6,
    Gossip = 7,
}

impl MsgKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(MsgKind::Ping),
            2 => Some(MsgKind::Pong),
            3 => Some(MsgKind::Data),
            4 => Some(MsgKind::Ack),
            5 => Some(MsgKind::Credit),
            6 => Some(MsgKind::Raft),
            7 => Some(MsgKind::Gossip),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireFrame {
    pub kind: MsgKind,
    pub flags: u16,
    pub seq: u64,
    pub from: NodeId,
    pub to: NodeId,
    pub payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    Incomplete,
    BadMagic,
    UnsupportedVersion(u8),
    UnknownKind(u8),
    HeaderChecksumMismatch,
    PayloadChecksumMismatch,
    PayloadTooLarge(usize),
}

fn read_u16(b: &[u8], at: usize) -> u16 {
    let mut arr = [0u8; 2];
    arr.copy_from_slice(&b[at..at + 2]);
    u16::from_le_bytes(arr)
}

fn read_u32(b: &[u8], at: usize) -> u32 {
    let mut arr = [0u8; 4];
    arr.copy_from_slice(&b[at..at + 4]);
    u32::from_le_bytes(arr)
}

fn read_u64(b: &[u8], at: usize) -> u64 {
    let mut arr = [0u8; 8];
    arr.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(arr)
}

impl WireFrame {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(WIRE_HEADER_LEN + self.payload.len() + WIRE_TRAILER_LEN);
        out.extend_from_slice(&WIRE_MAGIC);
        out.push(WIRE_VERSION);
        out.push(self.kind as u8);
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.extend_from_slice(&self.from.to_le_bytes());
        out.extend_from_slice(&self.to.to_le_bytes());
        out.extend_from_slice(&(self.payload.len() as u32).to_le_bytes());
        let hcrc = crc32c(&out[..36]);
        out.extend_from_slice(&hcrc.to_le_bytes());
        out.extend_from_slice(&self.payload);
        let pcrc = crc32c(&self.payload);
        out.extend_from_slice(&pcrc.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<(Self, usize), FrameError> {
        if data.len() < WIRE_HEADER_LEN {
            return Err(FrameError::Incomplete);
        }
        if data[0..4] != WIRE_MAGIC {
            return Err(FrameError::BadMagic);
        }
        let version = data[4];
        if version != WIRE_VERSION {
            return Err(FrameError::UnsupportedVersion(version));
        }
        let expected_hcrc = read_u32(data, 36);
        if crc32c(&data[..36]) != expected_hcrc {
            return Err(FrameError::HeaderChecksumMismatch);
        }
        let kind = MsgKind::from_u8(data[5]).ok_or(FrameError::UnknownKind(data[5]))?;
        let flags = read_u16(data, 6);
        let seq = read_u64(data, 8);
        let from = read_u64(data, 16);
        let to = read_u64(data, 24);
        let payload_len = read_u32(data, 32) as usize;
        if payload_len > MAX_PAYLOAD_LEN {
            return Err(FrameError::PayloadTooLarge(payload_len));
        }
        let total = WIRE_HEADER_LEN + payload_len + WIRE_TRAILER_LEN;
        if data.len() < total {
            return Err(FrameError::Incomplete);
        }
        let payload_start = WIRE_HEADER_LEN;
        let payload_end = payload_start + payload_len;
        let payload = &data[payload_start..payload_end];
        let expected_pcrc = read_u32(data, payload_end);
        if crc32c(payload) != expected_pcrc {
            return Err(FrameError::PayloadChecksumMismatch);
        }
        Ok((
            WireFrame {
                kind,
                flags,
                seq,
                from,
                to,
                payload: payload.to_vec(),
            },
            total,
        ))
    }
}

#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    pub fn next_frame(&mut self) -> Result<Option<WireFrame>, FrameError> {
        if self.buf.is_empty() {
            return Ok(None);
        }
        match WireFrame::decode(&self.buf) {
            Ok((frame, consumed)) => {
                self.buf.drain(0..consumed);
                Ok(Some(frame))
            }
            Err(FrameError::Incomplete) => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub fn buffered_len(&self) -> usize {
        self.buf.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_decoder_handles_one_byte_chunks_and_coalesced_frames() {
        let f1 = WireFrame {
            kind: MsgKind::Data,
            flags: 0,
            seq: 1,
            from: 10,
            to: 20,
            payload: b"hello-michi-net".to_vec(),
        };
        let f2 = WireFrame {
            kind: MsgKind::Raft,
            flags: 3,
            seq: 2,
            from: 20,
            to: 10,
            payload: b"vote-req".to_vec(),
        };
        let mut wire = f1.encode();
        wire.extend_from_slice(&f2.encode());

        let mut dec = FrameDecoder::new();
        let mut decoded = Vec::new();
        for &byte in &wire {
            dec.push(&[byte]);
            while let Some(frame) = dec.next_frame().unwrap() {
                decoded.push(frame);
            }
        }
        assert_eq!(decoded, vec![f1, f2]);
        assert_eq!(dec.buffered_len(), 0);
    }

    #[test]
    fn header_and_payload_bit_flips_are_rejected() {
        let frame = WireFrame {
            kind: MsgKind::Data,
            flags: 0,
            seq: 9,
            from: 1,
            to: 2,
            payload: b"integrity-check".to_vec(),
        };
        let mut bad_header = frame.encode();
        bad_header[10] ^= 0x04;
        assert_eq!(
            WireFrame::decode(&bad_header),
            Err(FrameError::HeaderChecksumMismatch)
        );

        let mut bad_payload = frame.encode();
        let p_idx = WIRE_HEADER_LEN + 2;
        bad_payload[p_idx] ^= 0x80;
        assert_eq!(
            WireFrame::decode(&bad_payload),
            Err(FrameError::PayloadChecksumMismatch)
        );
    }
}
