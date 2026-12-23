//! What the crate asks of the heap.
//!
//! The counting `#[global_allocator]` is process-wide, which is why these
//! tests are a target of their own rather than modules of `tests/main.rs`.
//! Counters are per-thread, so libtest's harness thread cannot add to a
//! measured window.

use flui_foundation::testing::heap::CountingAllocator;

mod file_store;
mod pointer_assembly;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;
