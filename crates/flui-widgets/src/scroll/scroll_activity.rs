//! [`ScrollActivity`]: what the scroll owners of a
//! [`Scrollable`](super::Scrollable) tell the activity subscribers of its
//! position (a floating header's reveal and snap, a scroll listener's
//! edges): whether a scroll is under way and the direction the user scrolls
//! in. The owners make their writes here, a programmatic animation's raise
//! included. Four writes end the activity elsewhere, where no owner acts:
//! the scrollable's state when its fling controller settles, when it
//! retires an owner and at dispose (`scrollable.rs`), and an
//! [`AnchoredDrag`](super::AnchoredDrag) that rests its child on an anchor
//! after the drag moving it is gone (`anchored_drag.rs`).
//!
//! The position resets its direction to idle when a scroll ends, and a run's
//! velocity is its spring's, not the user's. So the activity keeps the
//! direction the user's input last moved the view in, and a run that carries
//! a user's scroll on reports that one: a release's fling or settle, the
//! settle of a lifted press or of a key, a run rebuilt for new extents. Only
//! a release with velocity of its own records a new one. The activity
//! belongs to the scrollable's state, not to one owner, so an owner that
//! replaces another keeps what it recorded.
//!
//! Every write runs the position's activity listeners, which are user code.
//! Each write runs contained in the caller's [`FirstPanic`], so a listener
//! that panics leaves the rest of the operation, its end included, to run,
//! and its panic waits for the caller to resume.

use std::cell::Cell;

use flui_foundation::panic::FirstPanic;
use flui_rendering::view::ScrollDirection;
use flui_scheduler::PostFrameHandle;

use super::ScrollController;

/// The user's scroll direction for a move of `delta` offset units: a
/// growing offset scrolls in reverse.
fn user_direction(delta: f64) -> ScrollDirection {
    if delta > 0.0 {
        ScrollDirection::Reverse
    } else {
        ScrollDirection::Forward
    }
}

/// The activity a scrollable's owners report on its position, and the
/// direction the user last scrolled it in.
pub(crate) struct ScrollActivity {
    /// The direction the user's input last moved the view in, idle before
    /// any: what a run that carries the scroll on reports.
    direction: Cell<ScrollDirection>,
}

impl Default for ScrollActivity {
    fn default() -> Self {
        Self {
            direction: Cell::new(ScrollDirection::Idle),
        }
    }
}

impl ScrollActivity {
    /// A user's step of `delta` offset units on `controller`'s position:
    /// scrolling, in the step's direction, which is recorded.
    pub(crate) fn step(&self, controller: &ScrollController, delta: f64, failure: &mut FirstPanic) {
        self.raise(controller, failure);
        self.steer(controller, delta, failure);
    }

    /// The user's input moved the view by `delta` while the activity is
    /// raised: its direction is recorded and reported.
    pub(crate) fn steer(
        &self,
        controller: &ScrollController,
        delta: f64,
        failure: &mut FirstPanic,
    ) {
        self.direction.set(user_direction(delta));
        self.report(controller, failure);
    }

    /// A release whose velocity is `velocity` offset units per second moves
    /// the way the user flung: that direction is recorded.
    pub(crate) fn fling(&self, velocity: f64) {
        self.direction.set(user_direction(velocity));
    }

    /// A scroll begins, or goes on: the position reports it scrolling.
    #[expect(
        clippy::unused_self,
        reason = "every activity write goes through the scrollable's one activity, which records none for this one"
    )]
    pub(crate) fn raise(&self, controller: &ScrollController, failure: &mut FirstPanic) {
        let _: Option<()> = failure.contain(|| controller.writer().set_is_scrolling(true));
    }

    /// The position reports the recorded direction, unless none is
    /// recorded yet.
    pub(crate) fn report(&self, controller: &ScrollController, failure: &mut FirstPanic) {
        let direction = self.direction.get();
        if direction == ScrollDirection::Idle {
            return;
        }
        let _: Option<()> =
            failure.contain(|| controller.writer().set_user_scroll_direction(direction));
    }

    /// The scroll ended: the position reports it idle now.
    #[expect(
        clippy::unused_self,
        reason = "every activity write goes through the scrollable's one activity, which records none for this one"
    )]
    pub(crate) fn end(&self, controller: &ScrollController, failure: &mut FirstPanic) {
        let _: Option<()> = failure.contain(|| controller.writer().set_is_scrolling(false));
    }

    /// A move (a key, a wheel pulse, an assistive action or a reveal) ended
    /// where nothing carries it on: the activity ends after the frame that
    /// lays the moved offset out, if the scroll `rests` then, and at once
    /// without a frame to wait for. What began by that frame (a drag, a run
    /// of the fling controller) carries the scroll on and ends it.
    pub(crate) fn end_after_frame(
        &self,
        controller: &ScrollController,
        post_frame: Option<&PostFrameHandle>,
        rests: impl Fn() -> bool + 'static,
        failure: &mut FirstPanic,
    ) {
        let Some(post_frame) = post_frame else {
            self.end(controller, failure);
            return;
        };
        let ending = controller.clone();
        let scheduled = post_frame.schedule(move |_| {
            if rests() {
                ending.writer().set_is_scrolling(false);
            }
        });
        if scheduled.is_err() {
            self.end(controller, failure);
        }
    }
}
