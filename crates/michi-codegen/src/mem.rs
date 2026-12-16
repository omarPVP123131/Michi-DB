#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JitMemError(pub u32);

pub type JitFn = extern "C" fn(i64, i64, i64, i64) -> i64;

pub fn jit_supported() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64"))
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod imp {
    use core::arch::asm;

    use super::{JitFn, JitMemError};

    const SYS_MMAP: u64 = 9;
    const SYS_MPROTECT: u64 = 10;
    const SYS_MUNMAP: u64 = 11;

    const PROT_READ: u64 = 1;
    const PROT_WRITE: u64 = 2;
    const PROT_EXEC: u64 = 4;
    const MAP_PRIVATE: u64 = 2;
    const MAP_ANONYMOUS: u64 = 0x20;

    unsafe fn call3(n: u64, a: u64, b: u64, c: u64) -> i64 {
        let ret: i64;
        asm!(
            "syscall",
            inlateout("rax") (n as i64) => ret,
            in("rdi") a,
            in("rsi") b,
            in("rdx") c,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack)
        );
        ret
    }

    unsafe fn call6(n: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> i64 {
        let ret: i64;
        asm!(
            "syscall",
            inlateout("rax") (n as i64) => ret,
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
        ret
    }

    fn check(ret: i64) -> Result<u64, JitMemError> {
        if ret < 0 {
            Err(JitMemError(ret.wrapping_neg() as u32))
        } else {
            Ok(ret as u64)
        }
    }

    pub struct ExecBuffer {
        ptr: *mut u8,
        size: usize,
    }

    impl ExecBuffer {
        pub fn from_code(code: &[u8]) -> Result<Self, JitMemError> {
            let size = code.len().max(1).wrapping_add(4095) & !4095;
            let raw_ptr = check(unsafe {
                call6(
                    SYS_MMAP,
                    0,
                    size as u64,
                    PROT_READ | PROT_WRITE,
                    MAP_PRIVATE | MAP_ANONYMOUS,
                    (-1i64) as u64,
                    0,
                )
            })? as *mut u8;

            unsafe {
                core::ptr::copy_nonoverlapping(code.as_ptr(), raw_ptr, code.len());
            }

            if let Err(err) =
                check(unsafe { call3(SYS_MPROTECT, raw_ptr as u64, size as u64, PROT_READ | PROT_EXEC) })
            {
                unsafe {
                    call3(SYS_MUNMAP, raw_ptr as u64, size as u64, 0);
                }
                return Err(err);
            }

            Ok(Self { ptr: raw_ptr, size })
        }

        pub fn fn_at(&self, offset: usize) -> JitFn {
            assert!(offset < self.size);
            unsafe {
                let entry = self.ptr.add(offset);
                core::mem::transmute::<*const u8, JitFn>(entry)
            }
        }

        pub fn size(&self) -> usize {
            self.size
        }
    }

    impl Drop for ExecBuffer {
        fn drop(&mut self) {
            unsafe {
                call3(SYS_MUNMAP, self.ptr as u64, self.size as u64, 0);
            }
        }
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod imp {
    use super::{JitFn, JitMemError};

    pub struct ExecBuffer;

    impl ExecBuffer {
        pub fn from_code(_code: &[u8]) -> Result<Self, JitMemError> {
            Err(JitMemError(38))
        }

        pub fn fn_at(&self, _offset: usize) -> JitFn {
            panic!("JIT unsupported on this platform")
        }

        pub fn size(&self) -> usize {
            0
        }
    }
}

pub use imp::ExecBuffer;
