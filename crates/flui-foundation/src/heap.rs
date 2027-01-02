//! What a process holds on the heap: the bytes its Rust code asked for and has not given back, on every
//! thread.
//!
//! The system's own count is no stand-in for it, nor is the size of the process. Both hold what the
//! graphics driver keeps beside the application, which grows by megabytes as it warms up; and an
//! allocator keeps what is freed for the next request.
//!
//! A binary that installs [`CountingSystemAllocator`] as its global allocator is counted, and one
//! that does not answers [`None`]. The facade installs it with its `heap-count` feature, which
//! `flui check` builds with.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Isolates the process-wide byte counter onto its own 128-byte cache-line pair so threads
/// allocating concurrently do not contend on neighbouring statics.
#[repr(align(128))]
struct CacheAlignedCounter(AtomicUsize);

const _: () = assert!(align_of::<CacheAlignedCounter>() == 128);

/// The bytes held. A block counts from before it is handed out until after it is taken back, so no other
/// thread sees less than nothing.
static HELD: CacheAlignedCounter = CacheAlignedCounter(AtomicUsize::new(0));

/// The bytes the process holds now; none where its global allocator is not
/// [`CountingSystemAllocator`].
#[must_use]
pub fn held() -> Option<u64> {
    // Whoever asks in a process that counts has allocated something, so nothing is a count that is not kept.
    match HELD.0.load(Ordering::Relaxed) {
        0 => None,
        held => Some(held as u64),
    }
}

/// The system's allocator, counted. For a binary to install; its cost is one shared counter a request.
#[derive(Debug, Clone, Copy, Default)]
pub struct CountingSystemAllocator;

#[expect(
    unsafe_code,
    reason = "a global allocator that counts, then forwards to the system's"
)]
// SAFETY: every method forwards its arguments unchanged to the same method of `System`, so each block is
// resized and freed by the allocator that handed it out. The counting touches one atomic and allocates
// nothing.
unsafe impl GlobalAlloc for CountingSystemAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `layout` is the caller's own, forwarded unchanged.
        counted(layout, || unsafe { System.alloc(layout) })
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: `layout` is the caller's own, forwarded unchanged.
        counted(layout, || unsafe { System.alloc_zeroed(layout) })
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        // SAFETY: `block` and `layout` are the caller's own, forwarded unchanged.
        unsafe { System.dealloc(block, layout) };
        HELD.0.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        HELD.0.fetch_add(size, Ordering::Relaxed);
        // SAFETY: `block`, `layout` and `size` are the caller's own, forwarded unchanged.
        let moved = unsafe { System.realloc(block, layout, size) };
        // One that failed left the old block where it is.
        let gone = if moved.is_null() { size } else { layout.size() };
        HELD.0.fetch_sub(gone, Ordering::Relaxed);
        moved
    }
}

/// What `ask` hands out for `layout`, counted unless it is nothing.
fn counted(layout: Layout, ask: impl FnOnce() -> *mut u8) -> *mut u8 {
    HELD.0.fetch_add(layout.size(), Ordering::Relaxed);
    let block = ask();
    if block.is_null() {
        HELD.0.fetch_sub(layout.size(), Ordering::Relaxed);
    }
    block
}
