//! Proofs of the arena's allocator, for the Kani model checker.
//!
//! `cargo kani -p flui-foundation`, which `weekly.yml` runs, tries every size, alignment and order
//! these harnesses leave open, where a test tries the ones it draws. Each access is checked to stay
//! inside a live allocation. The bounds are small, so that a proof ends: three blocks of at most
//! [`LARGEST`] bytes, aligned to at most 32, one of which grows to three times that. A bound too
//! small proves a broken allocator too, so a new harness is first seen to fail on a mistake it is for.

use std::alloc::{Allocator, Layout};
use std::mem::ManuallyDrop;
use std::ptr::NonNull;

use super::FrameArena;

/// The most bytes a block is asked for.
const LARGEST: usize = 16;

/// A block some owner holds.
struct Block {
    ptr: NonNull<u8>,
    layout: Layout,
}

impl Block {
    /// The block is aligned, and its first and last byte can be written.
    fn assert_usable(&self) {
        let Self { ptr, layout } = self;
        assert!(ptr.addr().get().is_multiple_of(layout.align()));
        if layout.size() > 0 {
            // SAFETY: the block is `layout.size()` bytes the arena handed out; Kani checks it is.
            unsafe {
                ptr.write(1);
                ptr.add(layout.size() - 1).write(2);
            }
        }
    }

    fn is_apart_from(&self, other: &Self) -> bool {
        let (start, other_start) = (self.ptr.addr().get(), other.ptr.addr().get());
        let (size, other_size) = (self.layout.size(), other.layout.size());
        size == 0
            || other_size == 0
            || start + size <= other_start
            || other_start + other_size <= start
    }
}

fn any_layout(largest: usize, largest_shift: u32) -> Layout {
    let size: usize = kani::any();
    let shift: u32 = kani::any();
    kani::assume(size <= largest && shift <= largest_shift);
    Layout::from_size_align(size, 1 << shift).expect("a small layout is one")
}

fn take(arena: &FrameArena) -> Block {
    let layout = any_layout(LARGEST, 5);
    let ptr = arena
        .allocate(layout)
        .expect("the global allocator gives a chunk")
        .cast();
    let block = Block { ptr, layout };
    block.assert_usable();
    block
}

/// An arena with a chunk open and its cursor anywhere in it: near its end, the
/// next blocks need another.
fn opened_arena() -> ManuallyDrop<FrameArena> {
    // What the arena's own drop frees is std's `Vec`, which is not proved here.
    let arena = ManuallyDrop::new(FrameArena::new());
    let opened = (&*arena).allocate(Layout::new::<u8>());
    assert!(opened.is_ok());
    let cursor: usize = kani::any();
    kani::assume(cursor <= arena.capacity.get());
    arena.cursor.set(cursor);
    arena
}

/// Two blocks are taken, `change` is made to either, and a third is taken: those
/// still held are apart throughout.
fn blocks_stay_apart_through(change: impl FnOnce(&FrameArena, Block) -> Block) {
    let arena = opened_arena();
    let (first, second) = (take(&arena), take(&arena));
    assert!(first.is_apart_from(&second));
    let (changed, other) = if kani::any() {
        (first, second)
    } else {
        (second, first)
    };
    let changed = change(&arena, changed);
    changed.assert_usable();
    assert!(changed.is_apart_from(&other));
    let third = take(&arena);
    assert!(third.is_apart_from(&changed) && third.is_apart_from(&other));
}

/// From any cursor, for any size: a block lies past the cursor and inside the
/// chunk, the cursor moves to its end, and a block that does not fit moves
/// nothing.
#[kani::proof]
#[kani::unwind(3)]
fn a_block_lies_past_the_cursor_and_inside_the_chunk() {
    let arena = opened_arena();
    let cursor = arena.cursor.get();
    let layout = any_layout(isize::MAX as usize / 2, 12);
    kani::assume(layout.size() > 0);
    let base = arena.base.get().addr().get();
    if let Some(block) = arena.bump(layout) {
        let start = block.cast::<u8>().addr().get();
        assert!(start.is_multiple_of(layout.align()));
        assert!(start >= base + cursor);
        assert!(start + layout.size() <= base + arena.capacity.get());
        assert!(arena.cursor.get() == start + layout.size() - base);
    } else {
        assert!(arena.cursor.get() == cursor);
    }
}

#[kani::proof]
#[kani::unwind(4)]
fn a_free_leaves_the_other_blocks_apart() {
    blocks_stay_apart_through(|arena, block| {
        // SAFETY: the arena handed the block out with this layout, and nobody uses it after.
        unsafe { arena.deallocate(block.ptr, block.layout) };
        Block {
            ptr: NonNull::dangling(),
            layout: Layout::new::<()>(),
        }
    });
}

#[kani::proof]
#[kani::unwind(4)]
fn a_growth_leaves_the_other_blocks_apart() {
    blocks_stay_apart_through(|arena, block| {
        let layout = any_layout(3 * LARGEST, 5);
        kani::assume(layout.size() >= block.layout.size());
        // SAFETY: the arena handed the block out with its layout, and the new one is no smaller.
        let grown = unsafe { arena.grow(block.ptr, block.layout, layout) };
        let ptr = grown.expect("the global allocator gives a chunk").cast();
        Block { ptr, layout }
    });
}

#[kani::proof]
#[kani::unwind(4)]
fn a_shrink_leaves_the_other_blocks_apart() {
    blocks_stay_apart_through(|arena, block| {
        let layout = any_layout(LARGEST, 5);
        kani::assume(layout.size() <= block.layout.size());
        // SAFETY: the arena handed the block out with its layout, and the new one is no larger.
        let shrunk = unsafe { arena.shrink(block.ptr, block.layout, layout) };
        let ptr = shrunk.expect("the global allocator gives a chunk").cast();
        Block { ptr, layout }
    });
}
