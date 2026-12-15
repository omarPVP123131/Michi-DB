#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SysError(pub u32);

pub type SysResult<T> = Result<T, SysError>;

pub fn raw_syscalls_supported() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64"))
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod raw {
    use super::{SysError, SysResult};
    use core::arch::asm;

    const SYS_READ: u64 = 0;
    const SYS_WRITE: u64 = 1;
    const SYS_CLOSE: u64 = 3;
    const SYS_LSEEK: u64 = 8;
    const SYS_MMAP: u64 = 9;
    const SYS_MUNMAP: u64 = 11;
    const SYS_FSYNC: u64 = 74;
    const SYS_FTRUNCATE: u64 = 77;
    const SYS_OPENAT: u64 = 257;

    const AT_FDCWD: u64 = (-100i64) as u64;
    const O_RDWR: u64 = 2;
    const O_CREAT: u64 = 64;
    const O_TRUNC: u64 = 512;
    const O_CLOEXEC: u64 = 524288;
    const SEEK_SET: u64 = 0;
    const SEEK_END: u64 = 2;
    const PROT_READ: u64 = 1;
    const MAP_PRIVATE: u64 = 2;

    unsafe fn call3(number: u64, a: u64, b: u64, c: u64) -> i64 {
        let result: i64;
        asm!(
            "syscall",
            inlateout("rax") (number as i64) => result,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack)
        );
        result
    }

    unsafe fn call6(number: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> i64 {
        let result: i64;
        asm!(
            "syscall",
            inlateout("rax") (number as i64) => result,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            in("r10") d,
            in("r8") e,
            in("r9") f,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack)
        );
        result
    }

    fn check(result: i64) -> SysResult<u64> {
        if result < 0 {
            Err(SysError(result.wrapping_neg() as u32))
        } else {
            Ok(result as u64)
        }
    }

    fn c_string(path: &[u8]) -> SysResult<Vec<u8>> {
        if path.contains(&0) {
            return Err(SysError(22));
        }
        let mut out = Vec::with_capacity(path.len() + 1);
        out.extend_from_slice(path);
        out.push(0);
        Ok(out)
    }

    pub struct RawFile {
        fd: i32,
    }

    impl RawFile {
        pub fn create(path: &[u8]) -> SysResult<RawFile> {
            let cpath = c_string(path)?;
            let flags = O_RDWR | O_CREAT | O_TRUNC | O_CLOEXEC;
            let result = unsafe {
                call6(
                    SYS_OPENAT,
                    AT_FDCWD,
                    cpath.as_ptr() as u64,
                    flags,
                    0o600,
                    0,
                    0,
                )
            };
            Ok(RawFile {
                fd: check(result)? as i32,
            })
        }

        pub fn open(path: &[u8]) -> SysResult<RawFile> {
            let cpath = c_string(path)?;
            let result = unsafe {
                call6(
                    SYS_OPENAT,
                    AT_FDCWD,
                    cpath.as_ptr() as u64,
                    O_RDWR | O_CLOEXEC,
                    0,
                    0,
                    0,
                )
            };
            Ok(RawFile {
                fd: check(result)? as i32,
            })
        }

        pub fn open_or_create(path: &[u8]) -> SysResult<RawFile> {
            let cpath = c_string(path)?;
            let flags = O_RDWR | O_CREAT | O_CLOEXEC;
            let result = unsafe {
                call6(
                    SYS_OPENAT,
                    AT_FDCWD,
                    cpath.as_ptr() as u64,
                    flags,
                    0o600,
                    0,
                    0,
                )
            };
            Ok(RawFile {
                fd: check(result)? as i32,
            })
        }

        pub fn write_all(&self, mut data: &[u8]) -> SysResult<usize> {
            let total = data.len();
            while !data.is_empty() {
                let result = unsafe {
                    call3(
                        SYS_WRITE,
                        self.fd as u64,
                        data.as_ptr() as u64,
                        data.len() as u64,
                    )
                };
                let written = check(result)? as usize;
                if written == 0 {
                    return Err(SysError(5));
                }
                data = &data[written..];
            }
            Ok(total)
        }

        pub fn read_all(&self) -> SysResult<Vec<u8>> {
            let length = self.len()? as usize;
            let mut out = vec![0u8; length];
            let mut filled = 0usize;
            while filled < out.len() {
                let result = unsafe {
                    call3(
                        SYS_READ,
                        self.fd as u64,
                        out.as_mut_ptr().add(filled) as u64,
                        (out.len() - filled) as u64,
                    )
                };
                let read = check(result)? as usize;
                if read == 0 {
                    break;
                }
                filled += read;
            }
            out.truncate(filled);
            Ok(out)
        }

        pub fn len(&self) -> SysResult<u64> {
            let end = check(unsafe { call3(SYS_LSEEK, self.fd as u64, 0, SEEK_END) })?;
            check(unsafe { call3(SYS_LSEEK, self.fd as u64, 0, SEEK_SET) })?;
            Ok(end)
        }

        pub fn seek_end(&self) -> SysResult<u64> {
            check(unsafe { call3(SYS_LSEEK, self.fd as u64, 0, SEEK_END) })
        }

        pub fn seek_to(&self, offset: u64) -> SysResult<u64> {
            check(unsafe { call3(SYS_LSEEK, self.fd as u64, offset, SEEK_SET) })
        }

        pub fn truncate(&self, length: u64) -> SysResult<()> {
            check(unsafe { call3(SYS_FTRUNCATE, self.fd as u64, length, 0) })?;
            self.seek_to(length)?;
            Ok(())
        }

        pub fn fsync(&self) -> SysResult<()> {
            check(unsafe { call3(SYS_FSYNC, self.fd as u64, 0, 0) })?;
            Ok(())
        }

        pub fn mmap_ro(&self, length: usize) -> SysResult<Mmap> {
            let result = unsafe {
                call6(
                    SYS_MMAP,
                    0,
                    length as u64,
                    PROT_READ,
                    MAP_PRIVATE,
                    self.fd as u64,
                    0,
                )
            };
            let ptr = check(result)? as *const u8;
            Ok(Mmap { ptr, len: length })
        }
    }

    impl Drop for RawFile {
        fn drop(&mut self) {
            unsafe {
                call3(SYS_CLOSE, self.fd as u64, 0, 0);
            }
        }
    }

    pub struct Mmap {
        ptr: *const u8,
        len: usize,
    }

    impl Mmap {
        pub fn as_slice(&self) -> &[u8] {
            unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    impl Drop for Mmap {
        fn drop(&mut self) {
            unsafe {
                call3(SYS_MUNMAP, self.ptr as u64, self.len as u64, 0);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn raw_roundtrip_with_fsync_and_mmap() {
            let path = b"/tmp/michi-wal-raw-test.bin";
            let payload = b"michi-db-raw-syscalls".to_vec();
            let file = RawFile::create(path).unwrap();
            assert_eq!(file.write_all(&payload).unwrap(), payload.len());
            file.fsync().unwrap();
            let length = file.len().unwrap() as usize;
            assert_eq!(length, payload.len());
            {
                let map = file.mmap_ro(length).unwrap();
                assert_eq!(map.as_slice(), payload.as_slice());
            }
            assert_eq!(file.read_all().unwrap(), payload);
            drop(file);
            let _ = std::fs::remove_file("/tmp/michi-wal-raw-test.bin");
        }

        #[test]
        fn embedded_nul_is_rejected() {
            assert!(RawFile::create(b"bad\0path").is_err());
        }
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod stub {
    use super::{SysError, SysResult};

    pub struct RawFile;

    impl RawFile {
        pub fn create(_path: &[u8]) -> SysResult<RawFile> {
            Err(SysError(38))
        }

        pub fn open(_path: &[u8]) -> SysResult<RawFile> {
            Err(SysError(38))
        }

        pub fn open_or_create(_path: &[u8]) -> SysResult<RawFile> {
            Err(SysError(38))
        }

        pub fn write_all(&self, _data: &[u8]) -> SysResult<usize> {
            Err(SysError(38))
        }

        pub fn read_all(&self) -> SysResult<Vec<u8>> {
            Err(SysError(38))
        }

        pub fn len(&self) -> SysResult<u64> {
            Err(SysError(38))
        }

        pub fn seek_end(&self) -> SysResult<u64> {
            Err(SysError(38))
        }

        pub fn seek_to(&self, _offset: u64) -> SysResult<u64> {
            Err(SysError(38))
        }

        pub fn truncate(&self, _length: u64) -> SysResult<()> {
            Err(SysError(38))
        }

        pub fn fsync(&self) -> SysResult<()> {
            Err(SysError(38))
        }

        pub fn mmap_ro(&self, _length: usize) -> SysResult<Mmap> {
            Err(SysError(38))
        }
    }

    pub struct Mmap;

    impl Mmap {
        pub fn as_slice(&self) -> &[u8] {
            &[]
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub use raw::{Mmap, RawFile};

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub use stub::{Mmap, RawFile};
