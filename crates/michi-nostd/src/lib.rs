#![cfg_attr(not(test), no_std)]

pub mod alloc_mmap;
pub mod kv;
pub mod sys;

pub use alloc_mmap::{AllocStats, MmapAllocator, MmapBytes, GLOBAL_MMAP_ALLOC};
pub use kv::{run_workload_trace, NoStdKv};

#[cfg(test)]
mod tests {
    use super::*;
    use core::alloc::{GlobalAlloc, Layout};

    #[test]
    fn custom_mmap_allocator_allocs_reuses_and_handles_large() {
        let a = MmapAllocator::new();
        unsafe {
            let l1 = Layout::from_size_align(48, 8).unwrap();
            let p1 = a.alloc(l1);
            assert!(!p1.is_null());
            *p1 = 0x5a;
            a.dealloc(p1, l1);

            let p2 = a.alloc(l1);
            assert_eq!(p1, p2);
            a.dealloc(p2, l1);

            let big = Layout::from_size_align(8192, 64).unwrap();
            let pbig = a.alloc(big);
            assert!(!pbig.is_null());
            *pbig = 0xaa;
            *pbig.add(8191) = 0xbb;
            a.dealloc(pbig, big);
        }
        let st = a.stats();
        assert_eq!(st.allocs, 3);
        assert_eq!(st.deallocs, 3);
        assert_eq!(st.free_list_hits, 1);
        assert!(st.mmap_bytes >= 65_536 + 8192);
    }

    #[test]
    fn nostd_kv_durable_put_get_and_wal_replay() {
        let path = b"/tmp/michi-nostd-unit.wal\0";
        let (trace, replay_ok) = run_workload_trace(42, 40, Some(path)).unwrap();
        let _ = sys::sys_unlink(path);
        assert!(replay_ok);
        assert!(!trace.is_empty());
        let text = core::str::from_utf8(trace.as_slice()).unwrap();
        assert!(text.contains("I 1 "));
        assert!(text.contains("R 40 "));
    }
}
