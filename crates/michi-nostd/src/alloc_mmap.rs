use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::sys::{sys_mmap_anon, sys_munmap};

const NUM_CLASSES: usize = 8;
const MIN_CLASS_BYTES: usize = 16;
const MAX_SMALL_BYTES: usize = MIN_CLASS_BYTES << (NUM_CLASSES - 1);
const ARENA_CHUNK: usize = 65_536;
const PAGE_SIZE: usize = 4096;

#[repr(C)]
struct FreeNode {
    next: *mut FreeNode,
}

struct AllocState {
    free_lists: [*mut FreeNode; NUM_CLASSES],
    arena: *mut u8,
    arena_pos: usize,
    arena_cap: usize,
}

impl AllocState {
    const fn new() -> Self {
        Self {
            free_lists: [ptr::null_mut(); NUM_CLASSES],
            arena: ptr::null_mut(),
            arena_pos: 0,
            arena_cap: 0,
        }
    }
}

pub struct AllocStats {
    pub allocs: usize,
    pub deallocs: usize,
    pub free_list_hits: usize,
    pub mmap_bytes: usize,
}

pub struct MmapAllocator {
    lock: AtomicBool,
    state: UnsafeCell<AllocState>,
    allocs: AtomicUsize,
    deallocs: AtomicUsize,
    free_list_hits: AtomicUsize,
    mmap_bytes: AtomicUsize,
}

unsafe impl Sync for MmapAllocator {}

impl MmapAllocator {
    pub const fn new() -> Self {
        Self {
            lock: AtomicBool::new(false),
            state: UnsafeCell::new(AllocState::new()),
            allocs: AtomicUsize::new(0),
            deallocs: AtomicUsize::new(0),
            free_list_hits: AtomicUsize::new(0),
            mmap_bytes: AtomicUsize::new(0),
        }
    }

    pub fn stats(&self) -> AllocStats {
        AllocStats {
            allocs: self.allocs.load(Ordering::Relaxed),
            deallocs: self.deallocs.load(Ordering::Relaxed),
            free_list_hits: self.free_list_hits.load(Ordering::Relaxed),
            mmap_bytes: self.mmap_bytes.load(Ordering::Relaxed),
        }
    }

    fn acquire(&self) {
        while self
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
    }

    fn release(&self) {
        self.lock.store(false, Ordering::Release);
    }
}

pub static GLOBAL_MMAP_ALLOC: MmapAllocator = MmapAllocator::new();

fn size_class(size: usize, align: usize) -> Option<(usize, usize)> {
    let req = if size > align { size } else { align };
    if req > MAX_SMALL_BYTES {
        return None;
    }
    let mut cls = 0usize;
    let mut block = MIN_CLASS_BYTES;
    while block < req && cls + 1 < NUM_CLASSES {
        block <<= 1;
        cls += 1;
    }
    if block >= req {
        Some((cls, block))
    } else {
        None
    }
}

fn round_up(val: usize, align: usize) -> usize {
    (val + align - 1) & !(align - 1)
}

unsafe impl GlobalAlloc for MmapAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.allocs.fetch_add(1, Ordering::Relaxed);
        let size = layout.size().max(1);
        let align = layout.align().max(1);

        if let Some((cls, block)) = size_class(size, align) {
            self.acquire();
            let st = &mut *self.state.get();
            let head = st.free_lists[cls];
            if !head.is_null() {
                st.free_lists[cls] = (*head).next;
                self.release();
                self.free_list_hits.fetch_add(1, Ordering::Relaxed);
                return head as *mut u8;
            }

            let aligned_pos = round_up(st.arena_pos, block);
            if st.arena.is_null() || aligned_pos + block > st.arena_cap {
                let mem = sys_mmap_anon(ARENA_CHUNK);
                if mem.is_null() {
                    self.release();
                    return ptr::null_mut();
                }
                self.mmap_bytes.fetch_add(ARENA_CHUNK, Ordering::Relaxed);
                st.arena = mem;
                st.arena_pos = block;
                st.arena_cap = ARENA_CHUNK;
                self.release();
                return mem;
            }

            let ptr_out = st.arena.add(aligned_pos);
            st.arena_pos = aligned_pos + block;
            self.release();
            return ptr_out;
        }

        let header = align.max(16);
        let total = round_up(header + size, PAGE_SIZE);
        let base = sys_mmap_anon(total);
        if base.is_null() {
            return ptr::null_mut();
        }
        self.mmap_bytes.fetch_add(total, Ordering::Relaxed);
        let user_ptr = base.add(header);
        let meta_ptr = (user_ptr as *mut usize).sub(2);
        *meta_ptr = base as usize;
        *meta_ptr.add(1) = total;
        user_ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ptr.is_null() {
            return;
        }
        self.deallocs.fetch_add(1, Ordering::Relaxed);
        let size = layout.size().max(1);
        let align = layout.align().max(1);

        if let Some((cls, _block)) = size_class(size, align) {
            self.acquire();
            let st = &mut *self.state.get();
            let node = ptr as *mut FreeNode;
            (*node).next = st.free_lists[cls];
            st.free_lists[cls] = node;
            self.release();
            return;
        }

        let meta_ptr = (ptr as *const usize).sub(2);
        let base = *meta_ptr as *mut u8;
        let total = *meta_ptr.add(1);
        let _ = sys_munmap(base, total);
    }
}

pub struct MmapBytes {
    ptr: *mut u8,
    len: usize,
    cap: usize,
}

impl MmapBytes {
    pub fn new() -> Self {
        Self {
            ptr: ptr::null_mut(),
            len: 0,
            cap: 0,
        }
    }

    pub fn with_capacity(cap: usize) -> Self {
        let mut b = Self::new();
        if cap > 0 {
            b.reserve(cap);
        }
        b
    }

    pub fn from_slice(src: &[u8]) -> Self {
        let mut b = Self::with_capacity(src.len());
        b.extend_from_slice(src);
        b
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn as_slice(&self) -> &[u8] {
        if self.len == 0 {
            &[]
        } else {
            unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    pub fn reserve(&mut self, additional: usize) {
        let needed = self.len + additional;
        if needed <= self.cap {
            return;
        }
        let new_cap = if self.cap == 0 {
            needed.max(16)
        } else {
            (self.cap * 2).max(needed)
        };
        let new_layout = Layout::from_size_align(new_cap, 8).unwrap();
        let new_ptr = unsafe { GLOBAL_MMAP_ALLOC.alloc(new_layout) };
        if new_ptr.is_null() {
            panic!("mmap allocator oom");
        }
        if self.len > 0 {
            unsafe {
                ptr::copy_nonoverlapping(self.ptr, new_ptr, self.len);
            }
        }
        if self.cap > 0 {
            let old_layout = Layout::from_size_align(self.cap, 8).unwrap();
            unsafe { GLOBAL_MMAP_ALLOC.dealloc(self.ptr, old_layout) };
        }
        self.ptr = new_ptr;
        self.cap = new_cap;
    }

    pub fn push(&mut self, byte: u8) {
        self.reserve(1);
        unsafe {
            *self.ptr.add(self.len) = byte;
        }
        self.len += 1;
    }

    pub fn extend_from_slice(&mut self, src: &[u8]) {
        if src.is_empty() {
            return;
        }
        self.reserve(src.len());
        unsafe {
            ptr::copy_nonoverlapping(src.as_ptr(), self.ptr.add(self.len), src.len());
        }
        self.len += src.len();
    }
}

impl Drop for MmapBytes {
    fn drop(&mut self) {
        if self.cap > 0 && !self.ptr.is_null() {
            let layout = Layout::from_size_align(self.cap, 8).unwrap();
            unsafe { GLOBAL_MMAP_ALLOC.dealloc(self.ptr, layout) };
        }
    }
}
