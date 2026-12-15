use crate::checksum::crc32c;
use crate::varint::{decode_u64, encode_u64};

pub const MAGIC: [u8; 4] = *b"MCHI";
pub const FORMAT_VERSION: u8 = 1;
pub const HEADER_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Header = 0,
    Put = 1,
    Delete = 2,
}

impl Kind {
    pub fn from_u8(value: u8) -> Result<Kind, FormatError> {
        match value {
            0 => Ok(Kind::Header),
            1 => Ok(Kind::Put),
            2 => Ok(Kind::Delete),
            other => Err(FormatError::UnknownKind(other)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    TooShort(usize),
    BadMagic([u8; 4]),
    UnsupportedVersion(u8),
    ChecksumMismatch { expected: u32, actual: u32 },
    UnknownKind(u8),
    TruncatedPayload { expected: usize, actual: usize },
    BadVarint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub version: u8,
    pub kind: Kind,
    pub flags: u16,
    pub payload: Vec<u8>,
}

pub fn encode(kind: Kind, flags: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&MAGIC);
    out.push(FORMAT_VERSION);
    out.push(kind as u8);
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    let checksum = crc32c(&out[..12]);
    out.extend_from_slice(&checksum.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn decode(data: &[u8]) -> Result<Frame, FormatError> {
    if data.len() < HEADER_LEN {
        return Err(FormatError::TooShort(data.len()));
    }
    let mut magic = [0u8; 4];
    magic.copy_from_slice(&data[..4]);
    if magic != MAGIC {
        return Err(FormatError::BadMagic(magic));
    }
    let version = data[4];
    if version != FORMAT_VERSION {
        return Err(FormatError::UnsupportedVersion(version));
    }
    let mut checksum_bytes = [0u8; 4];
    checksum_bytes.copy_from_slice(&data[12..16]);
    let expected = u32::from_le_bytes(checksum_bytes);
    let actual = crc32c(&data[..12]);
    if expected != actual {
        return Err(FormatError::ChecksumMismatch { expected, actual });
    }
    let kind = Kind::from_u8(data[5])?;
    let mut flags_bytes = [0u8; 2];
    flags_bytes.copy_from_slice(&data[6..8]);
    let flags = u16::from_le_bytes(flags_bytes);
    let mut length_bytes = [0u8; 4];
    length_bytes.copy_from_slice(&data[8..12]);
    let length = u32::from_le_bytes(length_bytes) as usize;
    if data.len() < HEADER_LEN + length {
        return Err(FormatError::TruncatedPayload {
            expected: length,
            actual: data.len() - HEADER_LEN,
        });
    }
    Ok(Frame {
        version,
        kind,
        flags,
        payload: data[HEADER_LEN..HEADER_LEN + length].to_vec(),
    })
}

pub fn encode_put(key: &[u8], value: &[u8]) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&encode_u64(key.len() as u64));
    payload.extend_from_slice(&encode_u64(value.len() as u64));
    payload.extend_from_slice(key);
    payload.extend_from_slice(value);
    encode(Kind::Put, 0, &payload)
}

pub fn decode_put(payload: &[u8]) -> Result<(Vec<u8>, Vec<u8>), FormatError> {
    let (key_len, used) = decode_u64(payload).map_err(|_| FormatError::BadVarint)?;
    let (value_len, used2) =
        decode_u64(&payload[used..]).map_err(|_| FormatError::BadVarint)?;
    let start = used + used2;
    let key_len = key_len as usize;
    let value_len = value_len as usize;
    if payload.len() < start + key_len + value_len {
        return Err(FormatError::TruncatedPayload {
            expected: key_len + value_len,
            actual: payload.len().saturating_sub(start),
        });
    }
    let key = payload[start..start + key_len].to_vec();
    let value = payload[start + key_len..start + key_len + value_len].to_vec();
    Ok((key, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        let payload = b"michi-db-wal".to_vec();
        let frame = encode(Kind::Put, 0x1234, &payload);
        let decoded = decode(&frame).unwrap();
        assert_eq!(decoded.version, FORMAT_VERSION);
        assert_eq!(decoded.kind, Kind::Put);
        assert_eq!(decoded.flags, 0x1234);
        assert_eq!(decoded.payload, payload);
    }

    #[test]
    fn put_record_roundtrip() {
        let frame = encode_put(b"clave", b"valor-largo-de-prueba");
        let decoded = decode(&frame).unwrap();
        assert_eq!(decoded.kind, Kind::Put);
        assert_eq!(
            decode_put(&decoded.payload).unwrap(),
            (b"clave".to_vec(), b"valor-largo-de-prueba".to_vec())
        );
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut frame = encode(Kind::Header, 0, &[]);
        frame[0] ^= 1;
        assert!(matches!(decode(&frame), Err(FormatError::BadMagic(_))));
    }

    #[test]
    fn unsupported_version_is_rejected() {
        let mut frame = encode(Kind::Header, 0, &[]);
        frame[4] = 99;
        assert_eq!(
            decode(&frame),
            Err(FormatError::UnsupportedVersion(99))
        );
    }

    #[test]
    fn checksum_mismatch_is_rejected() {
        let mut frame = encode(Kind::Header, 0, &[]);
        frame[6] ^= 0x20;
        assert!(matches!(
            decode(&frame),
            Err(FormatError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn unknown_kind_is_rejected() {
        let mut frame = encode(Kind::Header, 0, &[]);
        frame[5] = 200;
        let checksum = crc32c(&frame[..12]).to_le_bytes();
        frame[12..16].copy_from_slice(&checksum);
        assert_eq!(decode(&frame), Err(FormatError::UnknownKind(200)));
    }

    #[test]
    fn truncated_payload_is_rejected() {
        let mut frame = encode_put(b"k", b"v");
        frame.pop();
        assert!(matches!(
            decode(&frame),
            Err(FormatError::TruncatedPayload { .. })
        ));
    }

    #[test]
    fn short_input_is_rejected() {
        assert_eq!(decode(&[]), Err(FormatError::TooShort(0)));
        assert_eq!(decode(&[0u8; 15]), Err(FormatError::TooShort(15)));
    }

    #[test]
    fn golden_format_is_stable() {
        assert_eq!(
            crate::render_golden(),
            include_str!("../golden/format-v1.txt")
        );
    }
}
