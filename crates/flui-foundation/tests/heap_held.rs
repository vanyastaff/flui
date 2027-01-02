//! The process-wide count of what is held on the heap.
//!
//! A target of its own, because a `#[global_allocator]` is the whole binary's, and one test, because
//! another would allocate beside it.

use std::hint::black_box;

use flui_foundation::heap::{CountingSystemAllocator, held};

#[global_allocator]
static HEAP: CountingSystemAllocator = CountingSystemAllocator;

/// Room for what the test's harness allocates on its own thread meanwhile.
const SLACK: u64 = 64 * 1024;

/// A block counts while it is held, whichever thread asked for it, gives it back or makes it larger.
#[test]
fn a_block_counts_while_it_is_held() {
    const BLOCK: usize = 8 << 20;
    let is = |bytes: u64, now: Option<u64>| {
        let now = now.expect("this binary counts");
        assert!(now.abs_diff(bytes) < SLACK, "{now} held, not {bytes}");
    };
    let before = held().expect("this binary counts");
    let mut block = std::thread::spawn(|| black_box(vec![0_u8; BLOCK]))
        .join()
        .expect("it allocates");
    is(before + BLOCK as u64, held());
    block.reserve_exact(2 * BLOCK);
    is(before + 3 * BLOCK as u64, held());
    block.truncate(1);
    block.shrink_to_fit();
    is(before, held());
    let mut unmade = Vec::<u8>::new();
    // The system hands out no such block.
    assert!(unmade.try_reserve_exact(isize::MAX.unsigned_abs()).is_err());
    is(before, held());
    let filled = black_box(Vec::<u8>::with_capacity(BLOCK));
    is(before + BLOCK as u64, held());
    drop((block, filled));
    is(before, held());
}
