#![no_std]
#![no_main]

use core::arch::global_asm;
use core::panic::PanicInfo;

use michi_nostd::sys::{sys_exit_group, sys_unlink, sys_write_all};
use michi_nostd::{run_workload_trace, MmapBytes, GLOBAL_MMAP_ALLOC};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    let _ = sys_write_all(2, b"michi-nostd panic\n");
    sys_exit_group(101)
}

#[no_mangle]
pub unsafe extern "C" fn memcpy(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    let mut i = 0;
    while i < n {
        *dst.add(i) = *src.add(i);
        i += 1;
    }
    dst
}

#[no_mangle]
pub unsafe extern "C" fn memmove(dst: *mut u8, src: *const u8, n: usize) -> *mut u8 {
    if (dst as usize) < (src as usize) {
        let mut i = 0;
        while i < n {
            *dst.add(i) = *src.add(i);
            i += 1;
        }
    } else if (dst as usize) > (src as usize) {
        let mut i = n;
        while i > 0 {
            i -= 1;
            *dst.add(i) = *src.add(i);
        }
    }
    dst
}

#[no_mangle]
pub unsafe extern "C" fn memset(dst: *mut u8, c: i32, n: usize) -> *mut u8 {
    let mut i = 0;
    while i < n {
        *dst.add(i) = c as u8;
        i += 1;
    }
    dst
}

#[no_mangle]
pub unsafe extern "C" fn memcmp(s1: *const u8, s2: *const u8, n: usize) -> i32 {
    let mut i = 0;
    while i < n {
        let a = *s1.add(i);
        let b = *s2.add(i);
        if a != b {
            return (a as i32) - (b as i32);
        }
        i += 1;
    }
    0
}

#[no_mangle]
pub unsafe extern "C" fn bcmp(s1: *const u8, s2: *const u8, n: usize) -> i32 {
    memcmp(s1, s2, n)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
global_asm!(
    ".global _start",
    "_start:",
    "xor rbp, rbp",
    "and rsp, -16",
    "call michi_nostd_entry",
    "ud2",
);

#[no_mangle]
pub extern "C" fn michi_nostd_entry() -> ! {
    let mut scratch = MmapBytes::with_capacity(64);
    for i in 0..64u8 {
        scratch.push(i);
    }
    drop(scratch);

    let wal_path = b"/tmp/michi-nostd-static-elf.wal\0";
    match run_workload_trace(42, 40, Some(wal_path)) {
        Ok((trace, replay_ok)) => {
            let _ = sys_unlink(wal_path);
            let _ = sys_write_all(1, trace.as_slice());
            let st = GLOBAL_MMAP_ALLOC.stats();
            if replay_ok && st.allocs > 0 && st.deallocs > 0 && st.free_list_hits > 0 {
                let _ = sys_write_all(1, b"NOSTD_SUMMARY replay_ok=true alloc_reuse=true\n");
                sys_exit_group(0);
            } else {
                let _ = sys_write_all(1, b"NOSTD_SUMMARY replay_ok=false\n");
                sys_exit_group(1);
            }
        }
        Err(_) => {
            let _ = sys_unlink(wal_path);
            let _ = sys_write_all(2, b"michi-nostd workload failed\n");
            sys_exit_group(2);
        }
    }
}
