//! Owner-local vectors a walk checks out and gives back, so a frame reuses
//! the allocations of the frames before it.

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};

use smallvec::SmallVec;

/// A buffer that holds more than this many bytes is wide: it is kept only
/// while passes go on using one.
const NARROW_BYTES: usize = 16 * 1024;

/// A wide buffer is freed when this many layout passes in a row did not take
/// it. More than one, because a frame that builds children while it lays
/// out runs several passes and the wide parent may be in the first only.
const WIDE_IDLE_PASSES: u32 = 8;

/// At most this many narrow buffers are kept idle, one per level of the
/// deepest walk that ran.
const MAX_IDLE_BUFFERS: usize = 256;

/// Idle buffers kept without a heap list of their own.
const IDLE_INLINE: usize = 8;

/// Idle vectors of `T`, owned by one `PipelineOwner`.
///
/// A checkout owns its vector outright, so a reentrant walk (a child's
/// layout under its parent's, a transform query from an authored transform)
/// takes a different one and no borrow of the pool spans code it does not
/// own. Every exit, unwinding included, gives the allocation back.
///
/// A parent of thousands of children needs a vector of hundreds of
/// kilobytes. While it is laid out every frame (a resize) the pool keeps that
/// vector, and [`Self::end_pass`] frees it once passes stop asking for one,
/// so a parent laid out once does not pin it for the owner's life. The two
/// widths are kept apart: a narrow checkout never takes a wide vector, so
/// only as many are wide as wide parents were nested in one walk. A vector
/// asked for as narrow that grew wide is freed: no narrow checkout would take
/// it again.
pub(super) struct BufferPool<T> {
    /// Inline for the shallow walks most frames run; a deeper one spills
    /// once and keeps the spill.
    idle: RefCell<SmallVec<[Vec<T>; IDLE_INLINE]>>,
    /// The idle wide vectors, the last one given back at the end.
    wide: RefCell<Vec<WideBuffer<T>>>,
}

struct WideBuffer<T> {
    items: Vec<T>,
    /// The passes that ended since a walk gave the vector back.
    idle_passes: u32,
}

/// Whether room for `capacity` items of `T` makes a buffer wide.
const fn is_wide<T>(capacity: usize) -> bool {
    capacity.saturating_mul(size_of::<T>()) > NARROW_BYTES
}

impl<T> Default for BufferPool<T> {
    fn default() -> Self {
        Self {
            idle: RefCell::new(SmallVec::new()),
            wide: RefCell::new(Vec::new()),
        }
    }
}

impl<T> BufferPool<T> {
    /// An empty vector that holds at least `capacity` items, reusing an idle
    /// allocation when there is one. A fresh one is sized exactly, not to
    /// `Vec`'s minimum growth step.
    pub(super) fn checkout(&self, capacity: usize) -> Pooled<'_, T> {
        let wide = is_wide::<T>(capacity);
        let kept = if wide {
            self.wide.borrow_mut().pop().map(|buffer| buffer.items)
        } else {
            self.idle.borrow_mut().pop()
        };
        let mut items = kept.unwrap_or_default();
        items.reserve_exact(capacity);
        Pooled {
            pool: self,
            wide,
            items,
        }
    }

    /// Ends a layout pass: a wide vector that [`WIDE_IDLE_PASSES`] passes in a
    /// row left idle is freed.
    pub(super) fn end_pass(&self) {
        self.wide.borrow_mut().retain_mut(|buffer| {
            buffer.idle_passes += 1;
            buffer.idle_passes < WIDE_IDLE_PASSES
        });
    }

    /// Frees every idle vector.
    pub(super) fn release_room(&self) {
        *self.idle.borrow_mut() = SmallVec::new();
        *self.wide.borrow_mut() = Vec::new();
    }

    /// The bytes the idle vectors hold.
    #[cfg(test)]
    pub(super) fn room_bytes(&self) -> usize {
        let idle = self.idle.borrow();
        let wide = self.wide.borrow();
        idle.iter()
            .chain(wide.iter().map(|buffer| &buffer.items))
            .map(|items| items.capacity() * size_of::<T>())
            .sum()
    }
}

/// A vector checked out of a [`BufferPool`]; dropping it gives it back.
pub(super) struct Pooled<'a, T> {
    pool: &'a BufferPool<T>,
    /// Whether it was asked for as a wide one.
    wide: bool,
    items: Vec<T>,
}

impl<T> Deref for Pooled<'_, T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Vec<T> {
        &self.items
    }
}

impl<T> DerefMut for Pooled<'_, T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        &mut self.items
    }
}

impl<T> Drop for Pooled<'_, T> {
    fn drop(&mut self) {
        let mut items = std::mem::take(&mut self.items);
        // The items' own `Drop` runs here, before the pool is borrowed.
        items.clear();
        if self.wide {
            self.pool.wide.borrow_mut().push(WideBuffer {
                items,
                idle_passes: 0,
            });
        } else if items.capacity() > 0 && !is_wide::<T>(items.capacity()) {
            let mut idle = self.pool.idle.borrow_mut();
            if idle.len() < MAX_IDLE_BUFFERS {
                idle.push(items);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BufferPool, NARROW_BYTES, WIDE_IDLE_PASSES};

    const WIDE: usize = NARROW_BYTES / size_of::<u64>() + 1;

    #[test]
    fn a_wide_vector_is_kept_while_passes_use_it_and_freed_once_they_stop() {
        let pool = BufferPool::<u64>::default();
        for _ in 0..WIDE_IDLE_PASSES * 2 {
            let list = pool.checkout(WIDE);
            assert_eq!(pool.room_bytes(), 0, "the walk holds the only vector");
            drop(list);
            pool.end_pass();
        }
        for _ in 2..WIDE_IDLE_PASSES {
            pool.end_pass();
        }
        assert_eq!(pool.room_bytes(), WIDE * size_of::<u64>());
        pool.end_pass();
        assert_eq!(pool.room_bytes(), 0);
    }

    #[test]
    fn a_list_that_grew_wide_after_its_checkout_is_not_kept() {
        let pool = BufferPool::<u64>::default();
        for _ in 0..3 {
            pool.checkout(0).extend(std::iter::repeat_n(0, WIDE));
        }
        assert_eq!(pool.room_bytes(), 0, "a query of a deep tree piles up none");
    }

    #[test]
    fn a_narrow_list_never_takes_a_wide_vector() {
        let pool = BufferPool::<u64>::default();
        drop(pool.checkout(WIDE));
        let narrow = pool.checkout(1);
        assert_eq!(narrow.capacity(), 1);
        drop(narrow);
        for _ in 0..WIDE_IDLE_PASSES {
            pool.end_pass();
        }
        assert_eq!(
            pool.room_bytes(),
            size_of::<u64>(),
            "the narrow vector stays"
        );
    }
}
