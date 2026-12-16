#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use core::arch::asm;

pub const SYS_READ: usize = 0;
pub const SYS_WRITE: usize = 1;
pub const SYS_CLOSE: usize = 3;
pub const SYS_MMAP: usize = 9;
pub const SYS_MUNMAP: usize = 11;
pub const SYS_FSYNC: usize = 74;
pub const SYS_EXIT_GROUP: usize = 231;
pub const SYS_OPENAT: usize = 257;
pub const SYS_UNLINKAT: usize = 263;

pub const AT_FDCWD: isize = -100;
pub const O_RDWR: usize = 2;
pub const O_CREAT: usize = 0o100;
pub const O_TRUNC: usize = 0o1000;
pub const PROT_READ: usize = 1;
pub const PROT_WRITE: usize = 2;
pub const MAP_PRIVATE: usize = 0x02;
pub const MAP_ANONYMOUS: usize = 0x20;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[inline(always)]
pub unsafe fn syscall1(num: usize, a1: usize) -> isize {
    let ret: isize;
    asm!(
        "syscall",
        in("rax") num,
        in("rdi") a1,
        lateout("rax") ret,
        out("rcx") _,
        out("r11") _,
        options(nostack)
    );
    ret
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[inline(always)]
pub unsafe fn syscall2(num: usize, a1: usize, a2: usize) -> isize {
    let ret: isize;
    asm!(
        "syscall",
        in("rax") num,
        in("rdi") a1,
        in("rsi") a2,
        lateout("rax") ret,
        out("rcx") _,
        out("r11") _,
        options(nostack)
    );
    ret
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[inline(always)]
pub unsafe fn syscall3(num: usize, a1: usize, a2: usize, a3: usize) -> isize {
    let ret: isize;
    asm!(
        "syscall",
        in("rax") num,
        in("rdi") a1,
        in("rsi") a2,
        in("rdx") a3,
        lateout("rax") ret,
        out("rcx") _,
        out("r11") _,
        options(nostack)
    );
    ret
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[inline(always)]
pub unsafe fn syscall4(num: usize, a1: usize, a2: usize, a3: usize, a4: usize) -> isize {
    let ret: isize;
    asm!(
        "syscall",
        in("rax") num,
        in("rdi") a1,
        in("rsi") a2,
        in("rdx") a3,
        in("r10") a4,
        lateout("rax") ret,
        out("rcx") _,
        out("r11") _,
        options(nostack)
    );
    ret
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[inline(always)]
pub unsafe fn syscall6(
    num: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    a6: usize,
) -> isize {
    let ret: isize;
    asm!(
        "syscall",
        in("rax") num,
        in("rdi") a1,
        in("rsi") a2,
        in("rdx") a3,
        in("r10") a4,
        in("r8") a5,
        in("r9") a6,
        lateout("rax") ret,
        out("rcx") _,
        out("r11") _,
        options(nostack)
    );
    ret
}

pub fn sys_write_all(fd: usize, mut buf: &[u8]) -> Result<(), isize> {
    while !buf.is_empty() {
        let n = unsafe { syscall3(SYS_WRITE, fd, buf.as_ptr() as usize, buf.len()) };
        if n <= 0 {
            return Err(n);
        }
        buf = &buf[n as usize..];
    }
    Ok(())
}

pub fn sys_read(fd: usize, buf: &mut [u8]) -> isize {
    unsafe { syscall3(SYS_READ, fd, buf.as_mut_ptr() as usize, buf.len()) }
}

pub fn sys_openat(cstr_path: &[u8], flags: usize, mode: usize) -> isize {
    unsafe {
        syscall4(
            SYS_OPENAT,
            AT_FDCWD as usize,
            cstr_path.as_ptr() as usize,
            flags,
            mode,
        )
    }
}

pub fn sys_fsync(fd: usize) -> isize {
    unsafe { syscall1(SYS_FSYNC, fd) }
}

pub fn sys_close(fd: usize) -> isize {
    unsafe { syscall1(SYS_CLOSE, fd) }
}

pub fn sys_unlink(cstr_path: &[u8]) -> isize {
    unsafe {
        syscall3(
            SYS_UNLINKAT,
            AT_FDCWD as usize,
            cstr_path.as_ptr() as usize,
            0,
        )
    }
}

pub fn sys_mmap_anon(len: usize) -> *mut u8 {
    let ret = unsafe {
        syscall6(
            SYS_MMAP,
            0,
            len,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS,
            usize::MAX,
            0,
        )
    };
    if ret < 0 && ret >= -4095 {
        core::ptr::null_mut()
    } else {
        ret as usize as *mut u8
    }
}

pub fn sys_munmap(ptr: *mut u8, len: usize) -> isize {
    unsafe { syscall2(SYS_MUNMAP, ptr as usize, len) }
}

pub fn sys_exit_group(code: usize) -> ! {
    unsafe {
        let _ = syscall1(SYS_EXIT_GROUP, code);
    }
    loop {
        core::hint::spin_loop();
    }
}
