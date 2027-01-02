//! Proofs of the arena's allocator, for the Kani model checker.
//!
//! `cargo kani -p flui-foundation`, which `weekly.yml` runs, tries every size, alignment and order
//! these harnesses leave open, where a test tries the ones it draws. Each access is checked to stay
//! inside a live allocation, and `grow` and `shrink` are checked to keep the bytes already written.
//! The bounds are small, so that a proof ends: three blocks of at most [`LARGEST`] bytes, aligned
//! to at most 32, one of which grows to three times that. A bound too small proves a broken
//! allocator too, so each harness is first seen to fail on a mistake it is for.

use std::alloc::{Allocator, Layout};
use std::mem::ManuallyDrop;
use std::ptr::NonNull;

use super::FrameArena;

/// The most bytes a block is asked for.
const LARGEST: usize = 16;

/// Byte pattern stamped at `index` inside a block so `grow` and `shrink` prove byte preservation.
const fn stamp(tag: u8, index: usize) -> u8 {
    tag.wrapping_add((index as u8).wrapping_mul(31))
}

/// A block some owner holds.
struct Block {
    ptr: NonNull<u8>,
    layout: Layout,
    tag: u8,
}

impl Block {
    /// The block is aligned, and every byte in it can be written with its deterministic signature.
    fn write_signature(&self) {
        let Self { ptr, layout, tag } = *self;
        assert!(ptr.addr().get().is_multiple_of(layout.align()));
        let mut i = 0;
        while i < layout.size() {
            // SAFETY: the block is `layout.size()` bytes the arena handed out; Kani checks it is.
            unsafe { ptr.add(i).write(stamp(tag, i)) };
            i += 1;
        }
    }

    /// Asserts the first `preserved` bytes still carry `self.tag`'s signature, and the tail is
    /// writable. Fails if `copy_nonoverlapping` in `grow` or `shrink` is omitted or short.
    fn assert_preserved_and_usable(&self, preserved: usize) {
        let Self { ptr, layout, tag } = *self;
        assert!(ptr.addr().get().is_multiple_of(layout.align()));
        assert!(preserved <= layout.size());
        let mut i = 0;
        while i < preserved {
            // SAFETY: `preserved <= layout.size()` lies inside the live block.
            let actual = unsafe { ptr.add(i).read() };
            assert!(actual == stamp(tag, i));
            i += 1;
        }
        if layout.size() > preserved {
            // SAFETY: `preserved` and `layout.size() - 1` lie inside the live block.
            unsafe {
                ptr.add(preserved).write(stamp(tag, preserved));
                ptr.add(layout.size() - 1)
                    .write(stamp(tag, layout.size() - 1));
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

fn take(arena: &FrameArena, tag: u8) -> Block {
    let layout = any_layout(LARGEST, 5);
    let ptr = arena
        .allocate(layout)
        .expect("the global allocator gives a chunk")
        .cast();
    let block = Block { ptr, layout, tag };
    block.write_signature();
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

/// Two blocks are taken and stamped, `change` transforms one and reports how many prefix bytes must
/// survive, and a third is taken: all live blocks stay disjoint and uncorrupted throughout.
fn blocks_stay_apart_through(change: impl FnOnce(&FrameArena, Block) -> (Block, usize)) {
    let arena = opened_arena();
    let (first, second) = (take(&arena, 0xA5), take(&arena, 0x5A));
    assert!(first.is_apart_from(&second));
    let (changed, other) = if kani::any() {
        (first, second)
    } else {
        (second, first)
    };
    let other_len = other.layout.size();
    let (changed, preserved) = change(&arena, changed);
    changed.assert_preserved_and_usable(preserved);
    other.assert_preserved_and_usable(other_len);
    assert!(changed.is_apart_from(&other));
    let third = take(&arena, 0x3C);
    assert!(third.is_apart_from(&changed) && third.is_apart_from(&other));
    changed.assert_preserved_and_usable(preserved);
    other.assert_preserved_and_usable(other_len);
}

/// On a fresh `FrameArena::new()`, `capacity` is zero and `base` is dangling: `bump` never hands
/// out a non-empty block from the dangling pointer, and `allocate` opens a properly aligned chunk
/// even when `align > CHUNK_ALIGN`.
#[kani::proof]
#[kani::unwind(20)]
fn an_unopened_arena_bumps_nothing_and_opens_aligned() {
    let arena = ManuallyDrop::new(FrameArena::new());
    let layout = any_layout(LARGEST, 6);
    if layout.size() > 0 {
        assert!(arena.bump(layout).is_none());
        assert!(arena.cursor.get() == 0);
    }
    let ptr = (&*arena)
        .allocate(layout)
        .expect("the global allocator gives a chunk")
        .cast::<u8>();
    let block = Block {
        ptr,
        layout,
        tag: 0x7E,
    };
    block.write_signature();
    block.assert_preserved_and_usable(layout.size());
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
#[kani::unwind(20)]
fn a_free_leaves_the_other_blocks_apart() {
    blocks_stay_apart_through(|arena, block| {
        // SAFETY: the arena handed the block out with this layout, and nobody uses it after.
        unsafe { arena.deallocate(block.ptr, block.layout) };
        (
            Block {
                ptr: NonNull::dangling(),
                layout: Layout::new::<()>(),
                tag: block.tag,
            },
            0,
        )
    });
}

#[kani::proof]
#[kani::unwind(20)]
fn a_growth_preserves_bytes_and_leaves_other_blocks_apart() {
    blocks_stay_apart_through(|arena, block| {
        let old_len = block.layout.size();
        let layout = any_layout(3 * LARGEST, 5);
        kani::assume(layout.size() >= old_len);
        // SAFETY: the arena handed the block out with its layout, and the new one is no smaller.
        let grown = unsafe { arena.grow(block.ptr, block.layout, layout) };
        let ptr = grown.expect("the global allocator gives a chunk").cast();
        (
            Block {
                ptr,
                layout,
                tag: block.tag,
            },
            old_len,
        )
    });
}

#[kani::proof]
#[kani::unwind(20)]
fn a_shrink_preserves_bytes_and_leaves_other_blocks_apart() {
    blocks_stay_apart_through(|arena, block| {
        let layout = any_layout(LARGEST, 5);
        kani::assume(layout.size() <= block.layout.size());
        let kept = layout.size();
        // SAFETY: the arena handed the block out with its layout, and the new one is no larger.
        let shrunk = unsafe { arena.shrink(block.ptr, block.layout, layout) };
        let ptr = shrunk.expect("the global allocator gives a chunk").cast();
        (
            Block {
                ptr,
                layout,
                tag: block.tag,
            },
            kept,
        )
    });
}
