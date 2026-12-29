//! The hit test a caller lends one dispatch, behind one type.
//!
//! The delivery of a packet is long, and generic over the caller's closure it would be compiled
//! for every caller. Here only the slot that holds the closure is generic.

use flui_foundation::geometry::Offset;

use crate::pointer::DownHit;

/// The hit test of one packet, lent by its caller: answered at most once, and dropped where the
/// owner of this value drops it, as the closure itself would be.
pub(super) struct HitTestOnce<'a>(&'a mut (dyn HitTestSlot + 'a));

impl<'a> HitTestOnce<'a> {
    /// Lends the closure in `slot`, which is empty once this value is gone.
    pub(super) fn new<F>(slot: &'a mut Option<F>) -> Self
    where
        F: FnOnce(Offset<f64>) -> DownHit,
    {
        Self(slot)
    }

    /// What is hit at `position`.
    pub(super) fn answer(self, position: Offset<f64>) -> DownHit {
        self.0.answer(position)
    }
}

impl Drop for HitTestOnce<'_> {
    fn drop(&mut self) {
        self.0.retire();
    }
}

trait HitTestSlot {
    fn answer(&mut self, position: Offset<f64>) -> DownHit;

    /// Drops the closure if nothing asked it.
    fn retire(&mut self);
}

impl<F> HitTestSlot for Option<F>
where
    F: FnOnce(Offset<f64>) -> DownHit,
{
    fn answer(&mut self, position: Offset<f64>) -> DownHit {
        let hit_test = self.take().expect("BUG: a packet is hit-tested once");
        hit_test(position)
    }

    fn retire(&mut self) {
        drop(self.take());
    }
}
