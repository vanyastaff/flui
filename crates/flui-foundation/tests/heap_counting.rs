//! The counting global allocator counts what this thread asks of the heap, and nothing else.
//!
//! A target of its own, because a `#[global_allocator]` is the whole binary's.

use std::hint::black_box;

use flui_foundation::RetiredStack;
use flui_foundation::testing::heap::{
    CountingAllocator, HeapCounts, largest_allocation_during, peak_live_bytes_during,
};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn a_binary_that_installs_the_allocator_reads_as_installed() {
    assert!(CountingAllocator::is_installed());
}

#[test]
fn a_window_counts_its_blocks_their_bytes_and_what_is_still_live() {
    let (counts, kept) = HeapCounts::during(|| black_box(Vec::<u8>::with_capacity(100)));
    assert_eq!(
        counts,
        HeapCounts {
            allocations: 1,
            reallocations: 0,
            allocated_bytes: 100,
            live_bytes: 100,
        }
    );
    let (freed, ()) = HeapCounts::during(|| drop(kept));
    assert_eq!(freed.allocations, 0, "a free is no allocation");
    assert_eq!(
        freed.live_bytes.cast_signed(),
        -100,
        "the freed block leaves the live bytes"
    );
}

#[test]
fn a_reallocation_is_one_block_of_its_new_size_and_frees_the_old_one() {
    let mut buffer = black_box(Vec::<u8>::with_capacity(16));
    let (counts, ()) = HeapCounts::during(|| buffer.reserve_exact(48));
    assert_eq!(
        counts,
        HeapCounts {
            allocations: 1,
            reallocations: 1,
            allocated_bytes: 48,
            live_bytes: 32,
        },
        "16 bytes grown to 48 asks for 48 and keeps 32 more live"
    );
    drop(buffer);
}

#[test]
fn another_threads_allocations_are_not_charged_to_this_one() {
    const BLOCK: usize = 1 << 20;
    // The thread is spawned before the window, so the window holds only its work and the join.
    let other = std::thread::spawn(|| {
        let (counts, block) = HeapCounts::during(|| black_box(vec![0_u8; BLOCK]));
        drop(block);
        counts.allocated_bytes
    });
    let (here, theirs) = HeapCounts::during(|| other.join().expect("the other thread allocates"));
    assert!(
        theirs >= BLOCK as u64,
        "the other thread counts its own block"
    );
    assert!(
        here.allocated_bytes < BLOCK as u64,
        "{} bytes charged here for a block another thread allocated",
        here.allocated_bytes
    );
}

#[test]
fn the_largest_block_of_a_window_is_its_own_and_the_enclosing_window_still_sees_it() {
    let (outer, inner) = largest_allocation_during(|| {
        drop(black_box(Vec::<u8>::with_capacity(4096)));
        let (inner, ()) =
            largest_allocation_during(|| drop(black_box(Vec::<u8>::with_capacity(512))));
        inner
    });
    assert_eq!(inner, 512, "the inner window reports only its own blocks");
    assert_eq!(
        outer, 4096,
        "the outer window keeps its larger block across the inner one"
    );

    let (outer, ()) = largest_allocation_during(|| {
        let (inner, ()) =
            largest_allocation_during(|| drop(black_box(Vec::<u8>::with_capacity(8192))));
        assert_eq!(inner, 8192);
    });
    assert_eq!(
        outer, 8192,
        "the outer window sees the inner window's block"
    );

    let (none, ()) = largest_allocation_during(|| {});
    assert_eq!(none, 0, "a window that asks for nothing reports zero");
}

/// Two blocks held together peak at their sum and the same two held one after the other
/// at the larger; an inner window measures from its own start and the outer one sees it.
#[test]
fn the_peak_of_a_window_is_what_it_held_at_once_above_its_start() {
    let held_before = black_box(Vec::<u8>::with_capacity(10_000));
    let (together, ()) = peak_live_bytes_during(|| {
        let first = black_box(Vec::<u8>::with_capacity(3000));
        let second = black_box(Vec::<u8>::with_capacity(1000));
        drop((first, second));
    });
    assert_eq!(together, 4000);
    let (apart, ()) = peak_live_bytes_during(|| {
        drop(black_box(Vec::<u8>::with_capacity(3000)));
        drop(black_box(Vec::<u8>::with_capacity(1000)));
    });
    assert_eq!(
        apart, 3000,
        "a block freed before the next is not held with it"
    );

    let (outer, inner) = peak_live_bytes_during(|| {
        let kept = black_box(Vec::<u8>::with_capacity(2000));
        drop(held_before);
        let (inner, ()) = peak_live_bytes_during(|| drop(black_box(Vec::<u8>::with_capacity(500))));
        drop(kept);
        inner
    });
    assert_eq!(inner, 500, "the inner window measures from its own start");
    assert_eq!(
        outer, 2000,
        "the outer window's peak stands though the inner one began below it"
    );

    let (outer, ()) = peak_live_bytes_during(|| {
        let kept = black_box(Vec::<u8>::with_capacity(1000));
        let (inner, ()) =
            peak_live_bytes_during(|| drop(black_box(Vec::<u8>::with_capacity(3000))));
        assert_eq!(inner, 3000);
        drop(kept);
    });
    assert_eq!(outer, 4000, "the outer window sees the inner window's peak");

    let (none, ()) = peak_live_bytes_during(|| {});
    assert_eq!(none, 0, "a window that holds nothing reports zero");
}

#[test]
fn a_seal_lease_asks_nothing_of_the_heap() {
    use flui_foundation::generation::SealPool;
    use flui_foundation::markers::Render;
    static TABLE: SealPool<Render> = SealPool::new();
    let (counts, ()) = HeapCounts::during(|| {
        let lease = black_box(TABLE.lease().expect("a fresh table has a free seal"));
        drop(lease);
        let again = black_box(TABLE.lease().expect("the seal came back"));
        drop(again);
    });
    assert_eq!(
        counts.allocations, 0,
        "a lease and its return allocate nothing"
    );
}

/// Fails where the values that left a tree wait in one buffer that doubles, or where an emptied
/// queue keeps the room of the removal that filled it.
#[test]
fn a_queue_of_retired_values_asks_for_what_waits_and_gives_it_back() {
    const VALUES: u64 = 5_000;
    type Value = [u64; 32];
    let size = size_of::<Value>() as u64;

    let mut retired_stack = RetiredStack::new();
    let (filled, ()) = HeapCounts::during(|| {
        for at in 0..VALUES {
            retired_stack.push([at; 32]);
        }
    });
    assert!(
        filled.allocated_bytes < VALUES * size * 6 / 5,
        "{VALUES} values of {size} bytes asked for {} bytes",
        filled.allocated_bytes
    );

    let (emptied, ()) = HeapCounts::during(|| while retired_stack.take_newest().is_some() {});
    assert_eq!(emptied.allocations, 0, "taking a value asks for nothing");
    let kept = filled.live_bytes.wrapping_add(emptied.live_bytes);
    // The first page, and the list of pages.
    assert!(kept < 260 * size, "an empty queue keeps {kept} bytes");
}

#[test]
fn a_binary_with_another_allocator_says_nothing_of_what_it_holds() {
    assert_eq!(flui_foundation::heap::held(), None);
}

/// A request the system allocator refuses returns no block, so it adds nothing to the thread's
/// allocation count, live bytes, largest block or peak live bytes.
///
/// Red-check: count `alloc` even when `INNER.alloc` returned null.
/// ```diff
/// src/testing/heap.rs
///          let ptr = unsafe { INNER.alloc(layout) };
/// -        if inner.is_some() && !ptr.is_null() {
/// +        if inner.is_some() {
/// ```
///
/// Red-check: count `alloc_zeroed` even when `INNER.alloc_zeroed` returned null.
/// ```diff
/// src/testing/heap.rs
///          let ptr = unsafe { INNER.alloc_zeroed(layout) };
/// -        if inner.is_some() && !ptr.is_null() {
/// +        if inner.is_some() {
/// ```
#[test]
fn a_refused_allocation_leaves_counts_and_peaks_at_zero() {
    use std::alloc::{Allocator, Global, Layout};

    let impossible =
        Layout::from_size_align(isize::MAX as usize - 7, 8).expect("aligned below isize::MAX");

    let (counts, (peak, (largest, ()))) = HeapCounts::during(|| {
        peak_live_bytes_during(|| {
            largest_allocation_during(|| {
                assert!(black_box(Global.allocate(impossible)).is_err());
                assert!(black_box(Global.allocate_zeroed(impossible)).is_err());
            })
        })
    });

    assert_eq!(
        counts,
        HeapCounts {
            allocations: 0,
            reallocations: 0,
            allocated_bytes: 0,
            live_bytes: 0,
        }
    );
    assert_eq!(largest, 0);
    assert_eq!(peak, 0);
}
