pub mod bitpack;
pub mod checksum;
pub mod format;
pub mod sys;
pub mod varint;
pub mod wal;

pub use bitpack::{pack, unpack, simd_available};
pub use checksum::{crc32c, crc32c_bitwise, xxhash64};
pub use format::{
    decode, decode_put, encode, encode_put, FormatError, Frame, Kind, FORMAT_VERSION, HEADER_LEN,
    MAGIC,
};
pub use sys::{
    fault_arm, fault_clear, fault_counters, fault_reset_counters, raw_syscalls_supported,
    FaultCounters, FaultKind, RawFile, SysError, SyscallOp,
};
pub use varint::{decode_u64, encode_u64};
pub use wal::{
    decode_record, encode_record, CommitReceipt, GroupCommitWal, ReplayMode, ReplayReport, Wal,
    WalError, WalOp, WalRecord, WalStats, WriteBatch,
};

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push_str(&format!("{:02x}", byte));
    }
    out
}

pub fn render_golden() -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "magic={} version={} header_len={}\n",
        String::from_utf8_lossy(&MAGIC),
        FORMAT_VERSION,
        HEADER_LEN
    ));
    out.push_str(&format!("crc32c(123456789)={:08x}\n", crc32c(b"123456789")));
    out.push_str(&format!("xxhash64(empty)={:016x}\n", xxhash64(b"", 0)));
    out.push_str(&format!("xxhash64(a)={:016x}\n", xxhash64(b"a", 0)));
    out.push_str(&format!("xxhash64(abc)={:016x}\n", xxhash64(b"abc", 0)));
    for value in [
        0u64,
        1,
        127,
        128,
        300,
        16_383,
        16_384,
        u32::MAX as u64,
        u64::MAX,
    ] {
        out.push_str(&format!(
            "varint({})={}\n",
            value,
            hex(&encode_u64(value))
        ));
    }
    let values = [
        0u32, 1, 2, 3, 15, 16, 254, 255, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    ];
    out.push_str(&format!("bitpack8={}\n", hex(&pack(&values, 8))));
    let frames = [
        ("empty", encode(Kind::Header, 0, b"")),
        ("put", encode_put(b"michi", b"wal-v1")),
        ("delete", encode(Kind::Delete, 0, b"k3")),
    ];
    for (name, bytes) in frames {
        out.push_str(&format!("frame({})={}\n", name, hex(&bytes)));
    }
    out
}

#[derive(Debug)]
pub enum SelftestError {
    Sys(SysError),
    Format(FormatError),
}

pub struct SelftestReport {
    pub raw_syscalls: bool,
    pub bytes_written: usize,
    pub fsynced: bool,
    pub mmap_len: usize,
    pub decoded_payload_len: usize,
    pub readback_matches: bool,
}

impl SelftestReport {
    pub fn is_ok(&self) -> bool {
        self.bytes_written > 0
            && self.fsynced
            && self.mmap_len == self.bytes_written
            && self.decoded_payload_len > 0
            && self.readback_matches
    }

    pub fn render(&self) -> String {
        format!(
            "raw_syscalls={} bytes_written={} fsynced={} mmap_len={} decoded_payload_len={} readback_matches={}\n",
            self.raw_syscalls,
            self.bytes_written,
            self.fsynced,
            self.mmap_len,
            self.decoded_payload_len,
            self.readback_matches
        )
    }
}

pub fn selftest(path: &[u8]) -> Result<SelftestReport, SelftestError> {
    let frame = encode_put(b"michi", b"wal-v1");
    let file = RawFile::create(path).map_err(SelftestError::Sys)?;
    let bytes_written = file.write_all(&frame).map_err(SelftestError::Sys)?;
    file.fsync().map_err(SelftestError::Sys)?;
    let length = file.len().map_err(SelftestError::Sys)? as usize;
    let (mmap_len, decoded_payload_len) = {
        let map = file.mmap_ro(length).map_err(SelftestError::Sys)?;
        let decoded = decode(map.as_slice()).map_err(SelftestError::Format)?;
        (map.as_slice().len(), decoded.payload.len())
    };
    let readback = file.read_all().map_err(SelftestError::Sys)?;
    let readback_matches = readback == frame;
    let _ = std::fs::remove_file(String::from_utf8_lossy(path).as_ref());
    Ok(SelftestReport {
        raw_syscalls: raw_syscalls_supported(),
        bytes_written,
        fsynced: true,
        mmap_len,
        decoded_payload_len,
        readback_matches,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selftest_uses_real_syscalls() {
        let path = b"/tmp/michi-wal-selftest.bin";
        let report = selftest(path).unwrap();
        assert!(report.raw_syscalls);
        assert!(report.is_ok(), "{}", report.render());
    }
}
