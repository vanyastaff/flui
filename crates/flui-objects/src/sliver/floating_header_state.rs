//! Where a floating header shows, and how it snaps: the state both header families keep.
//!
//! A floating header leaves with the content as it scrolls toward the end and returns, by the
//! distance scrolled, as soon as the content scrolls back toward the start, wherever the scroll
//! offset is. [`FloatingHeaderState`] holds that state machine and the snap animation for
//! [`RenderSliverFloatingExtentHeader`](super::RenderSliverFloatingExtentHeader), whose extents are
//! authored, and [`RenderSliverFloatingHeader`](super::RenderSliverFloatingHeader), whose extent is
//! its child's. Each owner passes the extent the header hides at and decides where a settle snaps
//! to; the arithmetic of the return is written once, here.
//!
//! # The effective scroll offset
//!
//! The header is drawn as if the content were scrolled to the effective scroll offset, which
//! stays within zero and the real scroll offset: zero shows the header whole, the hiding extent or
//! more hides it. The first layout takes the real offset. A later layout moves the effective
//! offset by the change of the real one when the content scrolled back (the real offset fell) or
//! the header is partly shown; otherwise it takes the real offset again.
//!
//! - A scroll toward the start moves it back only while the scroll is a reveal: the constraints'
//!   `user_scroll_direction` is `Forward`, or the last settle recorded a `Forward` scroll (a wheel
//!   or a pointer has no hold to name its direction while it moves). A reveal first pulls an
//!   effective offset past the hiding extent back to it, so the header returns by the distance
//!   scrolled however far the content had gone.
//! - A scroll toward the end always moves it forward, so the header leaves at the rate the content
//!   moves.
//!
//! # Snap
//!
//! A snap animates the effective offset to a target over the configured curve and duration. The
//! animation's controller is injected; the state subscribes to it while attached, and a tick only
//! marks layout. The layout that tick asks for reads the animation's value into the effective
//! offset when it differs from the value read last, so a layout that a real scroll causes after a
//! snap has settled is not pulled back to the snap's end. Snap commands carry a monotone epoch
//! and run once each.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::{
    Animatable, Animation, AnimationController, CurvedAnimation, SharedCurve, Tween, curves,
};
use flui_foundation::panic::FirstPanic;
use flui_rendering::{
    RenderUpdateImpact, constraints::SliverConstraints, pipeline::LocalRenderInvalidationHandle,
    view::ScrollDirection,
};

use crate::subscription::RenderSubscription;

/// A widget-layer instruction for a floating header's snap machinery,
/// stamped with a monotone epoch so redelivery through view updates is
/// idempotent: see `apply_snap_command` on the floating header render
/// objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapCommand {
    /// Strictly increasing per issuing widget; an epoch not newer than the
    /// last applied one is refused.
    pub epoch: u64,
    /// What the snap machinery should do.
    pub action: SnapAction,
}

/// The two things a scroll edge asks of a floating header's snap machinery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a scroll edge either ends a user scroll or begins one"
)]
pub enum SnapAction {
    /// A user scroll ended moving in `ScrollDirection`: settle the header to
    /// one of its edges. Each header decides which.
    Settle(ScrollDirection),
    /// A new user scroll began: an in-flight snap must yield to the finger
    /// immediately.
    Stop,
}

/// Specifies how a floating header snaps (animates) into or out of view.
///
/// Read when the widget's scroll-activity host delivers a settle command.
#[derive(Debug, Clone)]
pub struct FloatingHeaderSnapConfiguration {
    /// The snap animation curve.
    pub curve: SharedCurve,
    /// The snap animation's duration.
    pub duration: Duration,
}

impl FloatingHeaderSnapConfiguration {
    /// Creates a snap configuration with an explicit curve and duration.
    #[must_use]
    pub fn new(curve: SharedCurve, duration: Duration) -> Self {
        Self { curve, duration }
    }
}

impl Default for FloatingHeaderSnapConfiguration {
    fn default() -> Self {
        Self {
            curve: SharedCurve::new(curves::EASE),
            duration: Duration::from_millis(300),
        }
    }
}

/// The floating state of one header: its effective scroll offset, the real offset of its last
/// layout, and its snap animation with the controller's subscription.
pub(crate) struct FloatingHeaderState {
    /// Injected, already-built controller. `None` means this header never
    /// snaps: [`snap_to`](Self::snap_to) does nothing.
    controller: Option<AnimationController>,
    /// Rebuilt by [`snap_to`](Self::snap_to) for each snap.
    animation: Option<CurvedAnimation<SharedCurve>>,
    /// The span the animation interpolates over, rebuilt with it.
    float_tween: Tween<f64>,
    /// The animation value already read into `effective_scroll_offset`. A
    /// field of its own rather than a comparison with the effective offset:
    /// once a snap settles, real scrolls keep moving the effective offset, and
    /// comparing with the frozen animation value would pull it back on each
    /// later layout. `is_animating()` is no gate either: the status settles on
    /// the same tick the value reaches the target, which would skip that
    /// final value.
    last_synced_animation_value: Option<f64>,
    snap_configuration: Option<FloatingHeaderSnapConfiguration>,
    /// The real scroll offset of the last layout that completed, `None` before the first.
    last_actual_scroll_offset: Option<f64>,
    /// `None` before the first layout.
    effective_scroll_offset: Option<f64>,
    /// The direction of the last settled scroll, which lets a wheel or pointer
    /// scroll with no held direction keep revealing.
    last_started_scroll_direction: Option<ScrollDirection>,
    /// A settle admitted and not yet decided, in the direction of the scroll that ended: the
    /// next layout decides it. A stop drops it.
    owed_settle: Option<ScrollDirection>,
    /// The last [`SnapCommand::epoch`] applied.
    last_snap_epoch: u64,
    /// Value subscription, cancelled on detach or replacement.
    listener: Option<RenderSubscription>,
    invalidation: Option<LocalRenderInvalidationHandle>,
}

impl FloatingHeaderState {
    /// A header that has not laid out, snapping with `controller` when one is given.
    pub(crate) fn new(controller: Option<AnimationController>) -> Self {
        Self {
            controller,
            animation: None,
            float_tween: Tween::new(0.0, 0.0),
            last_synced_animation_value: None,
            snap_configuration: None,
            last_actual_scroll_offset: None,
            effective_scroll_offset: None,
            last_started_scroll_direction: None,
            owed_settle: None,
            last_snap_epoch: 0,
            listener: None,
            invalidation: None,
        }
    }

    pub(crate) fn set_snap_configuration(&mut self, snap: Option<FloatingHeaderSnapConfiguration>) {
        self.snap_configuration = snap;
    }

    /// The effective scroll offset of the last layout, `None` before the first.
    pub(crate) fn effective_scroll_offset(&self) -> Option<f64> {
        self.effective_scroll_offset
    }

    /// The real scroll offset of the last completed layout, `None` before the first.
    pub(crate) fn last_scroll_offset(&self) -> Option<f64> {
        self.last_actual_scroll_offset
    }

    pub(crate) fn update_scroll_start_direction(&mut self, direction: ScrollDirection) {
        self.last_started_scroll_direction = Some(direction);
    }

    /// Records the settle of an admitted command for the next layout to decide, and the direction
    /// of the scroll that ended. A settle the update path delivers can precede the layout of that
    /// scroll's last steps; that layout reads where the header shows once they are in.
    pub(crate) fn owe_settle(&mut self, direction: ScrollDirection) {
        self.last_started_scroll_direction = Some(direction);
        self.owed_settle = Some(direction);
    }

    /// The direction of a settle owed since the last layout, which it hands over once.
    pub(crate) fn take_owed_settle(&mut self) -> Option<ScrollDirection> {
        self.owed_settle.take()
    }

    /// The action of `command` when its epoch is newer than the last one applied, which it then
    /// becomes; `None` for a command already applied or older.
    pub(crate) fn admit(&mut self, command: SnapCommand) -> Option<SnapAction> {
        if command.epoch <= self.last_snap_epoch {
            return None;
        }
        self.last_snap_epoch = command.epoch;
        Some(command.action)
    }

    /// Animates the effective offset from where it is to `end_value`. Does nothing without a snap
    /// configuration or a controller.
    pub(crate) fn snap_to(&mut self, end_value: f64) {
        let Some(snap) = self.snap_configuration.clone() else {
            return;
        };
        let Some(controller) = self.controller.as_ref() else {
            return;
        };
        controller.set_duration(snap.duration);
        let begin = self.effective_scroll_offset.unwrap_or(0.0);
        self.float_tween = Tween::new(begin, end_value);
        let parent: Rc<dyn Animation<f64>> = Rc::new(controller.clone());
        self.animation = Some(CurvedAnimation::new(parent, snap.curve));
        // `forward_from(0.0)` jumps the controller to zero, where the tween reads `begin`: the
        // marker starts there, so a layout reads a change only once the controller moves.
        self.last_synced_animation_value = Some(begin);
        let _ = controller.forward_from(0.0);
    }

    /// Moves the end of a snap in flight from the hiding place `from` to `to`, where the header
    /// hides once its extent changed: a snap that hid at the old extent would leave the grown part
    /// showing, and settles no further. A snap to another end (open) keeps it.
    pub(crate) fn retarget_hiding_snap(&mut self, from: f64, to: f64) {
        let Some(animation) = self.animation.as_ref() else {
            return;
        };
        if animation.is_animating() && self.float_tween.end == from {
            self.float_tween.end = to;
        }
    }

    /// Stops an in-flight snap, and drops a settle owed to the next layout.
    pub(crate) fn stop_snap(&mut self) {
        self.owed_settle = None;
        if let Some(controller) = self.controller.as_ref() {
            let _ = controller.stop();
        }
    }

    /// Replaces the controller, moving the layout subscription to the new one when attached. The
    /// outgoing controller is dropped after the subscription is closed; the first panic of the
    /// close, the subscribe and the drop is resumed once all three ran.
    pub(crate) fn set_controller(&mut self, controller: Option<AnimationController>) {
        let outgoing = std::mem::replace(&mut self.controller, controller);
        let listener = self.listener.take();
        let mut failure = FirstPanic::new();
        if let Some(listener) = listener {
            listener.close(&mut failure);
        }
        failure.contain(|| self.subscribe());
        failure.retire(outgoing);
        failure.resume();
    }

    fn subscribe(&mut self) {
        if let (Some(controller), Some(handle)) =
            (self.controller.as_ref(), self.invalidation.clone())
        {
            let mut failure = FirstPanic::new();
            self.listener = RenderSubscription::subscribe(
                || Some(Rc::new(controller.clone())),
                Some(&handle),
                RenderUpdateImpact::LAYOUT,
                &mut failure,
            );
            failure.resume();
        }
    }

    /// Takes the invalidation handle and subscribes to the controller.
    pub(crate) fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.invalidation = Some(handle);
        self.set_controller(self.controller.clone());
    }

    /// Withdraws the invalidation handle and closes the subscription. The controller is the
    /// widget's: it is neither stopped nor disposed here, since `detach` also runs on a reparent
    /// that attaches again.
    pub(crate) fn detach(&mut self) {
        self.invalidation = None;
        if let Some(subscription) = self.listener.take() {
            let mut failure = FirstPanic::new();
            subscription.close(&mut failure);
            failure.resume();
        }
    }

    /// The step a layout under `constraints` of a header that hides at `hidden_at` takes: a snap's
    /// new value, then the scroll since the last layout. It changes nothing: a layout refused
    /// below, because its child's text is still being prepared, takes the same step again.
    pub(crate) fn step(&self, constraints: &SliverConstraints, hidden_at: f64) -> FloatStep {
        let scroll_offset = constraints.scroll_offset;
        let snapped = self
            .animation
            .as_ref()
            .map(|animation| self.float_tween.transform(animation.value()));
        let before = match snapped {
            Some(value) if self.last_synced_animation_value != snapped => Some(value),
            _ => self.effective_scroll_offset,
        }
        .unwrap_or(0.0);
        let comes_back = constraints.user_scroll_direction == ScrollDirection::Forward
            || self.last_started_scroll_direction == Some(ScrollDirection::Forward);
        let effective = match self.last_actual_scroll_offset {
            Some(last_actual) if scroll_offset < last_actual || before < hidden_at => {
                let delta = last_actual - scroll_offset;
                let (from, back) = if comes_back {
                    (before.min(hidden_at), delta)
                } else {
                    // A scroll toward the start that is not a reveal is noise: only hiding moves.
                    (before, delta.min(0.0))
                };
                (from - back).clamp(0.0, scroll_offset)
            }
            _ => scroll_offset,
        };
        FloatStep {
            effective,
            comes_back,
            scroll_offset,
            snapped,
        }
    }

    /// Takes the step of a layout that completed.
    pub(crate) fn commit(&mut self, step: FloatStep) {
        self.effective_scroll_offset = Some(step.effective);
        self.last_actual_scroll_offset = Some(step.scroll_offset);
        self.last_synced_animation_value = step.snapped.or(self.last_synced_animation_value);
    }
}

/// Where one layout moves a floating header. Dropped uncommitted, the header has not moved.
#[derive(Clone, Copy, Debug)]
#[must_use = "a step moves the header only once it is committed"]
pub(crate) struct FloatStep {
    /// The effective scroll offset of the layout that computed it.
    pub(crate) effective: f64,
    /// Whether a scroll toward the start shows it again before its place in the content comes by.
    pub(crate) comes_back: bool,
    scroll_offset: f64,
    /// The snap's value the step read.
    snapped: Option<f64>,
}

impl FloatStep {
    #[cfg(test)]
    pub(crate) fn at(effective: f64, comes_back: bool) -> Self {
        Self {
            effective,
            comes_back,
            scroll_offset: f64::INFINITY,
            snapped: None,
        }
    }

    /// Whether a scroll toward the start shows more of it at once, up to the whole of it, and it stays
    /// then: it comes back, or it is no farther hidden than its place in the content is.
    pub(crate) fn is_shown_from_its_place(&self) -> bool {
        self.comes_back || self.effective >= self.scroll_offset
    }

    /// As it is for a header that is drawn no farther away than `extent`.
    pub(crate) fn hidden_up_to(self, extent: f64) -> Self {
        Self {
            effective: self.effective.min(extent),
            ..self
        }
    }
}
