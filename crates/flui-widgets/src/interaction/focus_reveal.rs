//! Where shown focus goes to be seen: a [`Focus`](super::Focus) whose node
//! takes the primary focus while focus is shown (keyboard traversal,
//! assistive technology, or a key pressed since the last pointer press)
//! hands its rectangle to the nearest [`FocusRevealScope`] above it.
//!
//! A scope is a widget that can expose part of its subtree: a scrollable
//! moves its offset, a collapsing header expands. Each scope reveals what
//! it is handed, then hands the part of it that lies in its own bounds to
//! the scope above (ADR-0168's nearest-first walk), so a row in a list in a
//! pager is brought into the list's viewport and the list into the pager's.
//! Every rectangle is in root coordinates from the last layout, so a scope
//! never waits for the layout its own move causes before handing on.

use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Rect, Size};
use flui_view::impl_inherited_view;
use flui_view::prelude::*;

/// A widget that can expose part of its subtree.
pub(crate) trait RevealTarget {
    /// Bring `rect`, in root coordinates, into view as far as this target
    /// can, and hand on to the scope above it. `target` names the focused
    /// render node when known, so a scrollable can read any leading
    /// obstruction in front of it. A target that moves for it leaves `clearance` above and below it,
    /// where the view has the room; the clearance is not itself what is to show.
    fn reveal(&self, rect: Rect<f64>, clearance: f64, target: Option<RenderId>);

    /// How much this target and those above it can show, wherever they stand. A scroll, a header it
    /// collapses or a pinch moves them and takes nothing of it, a keyboard under the page does.
    fn room(&self) -> Size<f64>;
}

/// A shared [`RevealTarget`], compared by identity.
pub(crate) type SharedRevealTarget = Rc<dyn RevealTarget>;

/// Publishes the nearest [`RevealTarget`] to a subtree.
#[derive(Clone)]
pub(crate) struct FocusRevealScope {
    target: SharedRevealTarget,
    child: BoxedView,
}

impl std::fmt::Debug for FocusRevealScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusRevealScope").finish_non_exhaustive()
    }
}

impl FocusRevealScope {
    pub(crate) fn new(target: SharedRevealTarget, child: impl IntoView) -> Self {
        Self {
            target,
            child: child.into_view().boxed(),
        }
    }

    /// The nearest target above `ctx`, depending on it.
    pub(crate) fn of(ctx: &dyn BuildContext) -> Option<SharedRevealTarget> {
        ctx.depend_on::<Self, _>(|scope| Rc::clone(&scope.target))
    }
}

impl InheritedView for FocusRevealScope {
    type Data = SharedRevealTarget;

    fn data(&self) -> &Self::Data {
        &self.target
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        !Rc::ptr_eq(&self.target, &old.target)
    }
}

impl_inherited_view!(FocusRevealScope);

/// How far `rect` moves along one axis to come into the span
/// `viewport_start..viewport_end`: the distance of its nearest obscured edge,
/// none when it shows, or when it covers the span, even flush with one of its
/// edges. Positive when the rectangle lies past the span's end.
pub(crate) fn reveal_distance(start: f64, end: f64, viewport_start: f64, viewport_end: f64) -> f64 {
    if start <= viewport_start && end >= viewport_end {
        0.0
    } else if start < viewport_start {
        start - viewport_start
    } else if end > viewport_end {
        end - viewport_end
    } else {
        0.0
    }
}

/// [`reveal_distance`] of `start..end` with `clearance` on both sides of it, or with as much of it
/// as the span has room for.
pub(crate) fn reveal_distance_clear_by(
    clearance: f64,
    start: f64,
    end: f64,
    viewport_start: f64,
    viewport_end: f64,
) -> f64 {
    let room = ((viewport_end - viewport_start) - (end - start)) / 2.0;
    let clearance = clearance.min(room).max(0.0);
    reveal_distance(
        start - clearance,
        end + clearance,
        viewport_start,
        viewport_end,
    )
}

/// [`RevealTarget::room`] of a target that shows `own` under the scope `above` it.
pub(crate) fn room_under(own: Size<f64>, above: Option<&SharedRevealTarget>) -> Size<f64> {
    let above = above.map_or(Size::ZERO, |above| above.room());
    Size::new(own.width + above.width, own.height + above.height)
}

#[cfg(test)]
mod tests {
    use super::{reveal_distance, reveal_distance_clear_by};

    #[test]
    fn a_rect_that_covers_the_span_stays_put_even_on_a_shared_edge() {
        // Larger than the 0..100 span and covering it, flush with either edge.
        assert_eq!(reveal_distance(0.0, 200.0, 0.0, 100.0), 0.0);
        assert_eq!(reveal_distance(-100.0, 100.0, 0.0, 100.0), 0.0);
        assert_eq!(reveal_distance(-50.0, 150.0, 0.0, 100.0), 0.0);
    }

    #[test]
    fn a_rect_moves_its_nearest_obscured_edge_into_the_span() {
        assert_eq!(reveal_distance(20.0, 80.0, 0.0, 100.0), 0.0);
        assert_eq!(reveal_distance(-30.0, 30.0, 0.0, 100.0), -30.0);
        assert_eq!(reveal_distance(70.0, 130.0, 0.0, 100.0), 30.0);
    }

    #[test]
    fn a_clearance_gives_way_in_a_span_that_has_no_room_for_it() {
        assert_eq!(reveal_distance_clear_by(20.0, 70.0, 90.0, 0.0, 100.0), 10.0);
        assert_eq!(reveal_distance_clear_by(20.0, 25.0, 45.0, 0.0, 30.0), 20.0);
        assert_eq!(reveal_distance_clear_by(20.0, 0.0, 40.0, 0.0, 30.0), 0.0);
    }
}
