//! Android API 33+ `OnBackInvokedCallback` registration state model
//! (ADR-0255 decision 3, ADR-0377).
//!
//! Android 13 and later route system Back through the Activity's
//! `OnBackInvokedDispatcher` instead of `KEYCODE_BACK` when the manifest sets
//! `android:enableOnBackInvokedCallback="true"`. To preserve Android's native
//! predictive back-to-home animation at the root route, the window registers an
//! `OnBackInvokedCallback` proxy (at `PRIORITY_DEFAULT`, `0`) only while the
//! presentation's active route tree reports `handles_back == true`, and
//! unregisters it as soon as `handles_back` becomes `false`, the Activity's
//! window detaches, or the window retires.

#![forbid(unsafe_code)]

/// What one state check asks of `OnBackInvokedDispatcher` on the Java main
/// thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackRegistrationStep {
    /// Register the window's callback proxy at `PRIORITY_DEFAULT` (`0`).
    Register,
    /// Unregister the window's callback proxy.
    Unregister,
    /// Keep the dispatcher's registration as it stands.
    NoChange,
}

/// Tracks whether a window wants to intercept system Back, whether its Activity
/// window is attached, whether it has retired, and whether its callback is
/// currently registered with `OnBackInvokedDispatcher`.
///
/// [`Self::plan`] inspects what JNI action is owed without mutating
/// `registered`; [`Self::commit`] records the outcome only after the JNI call
/// succeeds, so a failed registration or unregistration never leaves the state
/// wedged out of sync with Android.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackInvokedRegistration {
    wanted: bool,
    attached: bool,
    retired: bool,
    registered: bool,
}

impl BackInvokedRegistration {
    #[must_use]
    pub(crate) const fn new(attached: bool) -> Self {
        Self {
            wanted: false,
            attached,
            retired: false,
            registered: false,
        }
    }

    /// Update whether the presentation's route tree handles system Back.
    pub(crate) fn set_wanted(&mut self, handles_back: bool) {
        if !self.retired {
            self.wanted = handles_back;
        }
    }

    /// Update whether the Activity currently has an attached window.
    pub(crate) fn set_activity_attached(&mut self, attached: bool) {
        if !self.retired {
            self.attached = attached;
        }
    }

    /// Permanently retire this registration when the window closes.
    pub(crate) fn retire(&mut self) {
        self.retired = true;
        self.wanted = false;
        self.attached = false;
    }

    /// Whether the window has permanently retired.
    #[must_use]
    pub(crate) const fn is_retired(&self) -> bool {
        self.retired
    }

    /// Whether the callback is currently registered with Android.
    #[must_use]
    pub(crate) const fn is_registered(&self) -> bool {
        self.registered
    }

    /// Compute the next JNI step owed to reconcile `registered` with
    /// `(wanted, attached, retired)` without advancing `registered` yet.
    #[must_use]
    pub(crate) const fn plan(&self) -> BackRegistrationStep {
        let should_register = !self.retired && self.wanted && self.attached;
        match (self.registered, should_register) {
            (false, true) => BackRegistrationStep::Register,
            (true, false) => BackRegistrationStep::Unregister,
            (true, true) | (false, false) => BackRegistrationStep::NoChange,
        }
    }

    /// Record that `step` completed on `OnBackInvokedDispatcher`.
    pub(crate) fn commit(&mut self, step: BackRegistrationStep) {
        match step {
            BackRegistrationStep::Register => self.registered = true,
            BackRegistrationStep::Unregister => self.registered = false,
            BackRegistrationStep::NoChange => {}
        }
    }
}

/// Pure-Rust sanitizer for Android 14+ `OnBackAnimationCallback` gesture
/// events (ADR-0547).
///
/// Enforces balanced `Started -> Progressed* -> Committed | Cancelled`
/// transitions, ignores non-finite progress values, clamps progress into
/// `0.0..=1.0`, sanitizes non-finite touch coordinates to `0.0`, and emits a
/// synthetic `Cancelled` if the window retires mid-gesture so no route stays
/// stuck mid-transition.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "pure Android predictive-back state machine; JNI OnBackAnimationCallback bridge is tracked in docs/gaps.md"
    )
)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PredictiveBackState {
    active_edge: Option<flui_platform::BackGestureEdge>,
    retired: bool,
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "pure Android predictive-back state machine; JNI OnBackAnimationCallback bridge is tracked in docs/gaps.md"
    )
)]
impl PredictiveBackState {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            active_edge: None,
            retired: false,
        }
    }

    #[must_use]
    pub(crate) const fn is_in_gesture(&self) -> bool {
        self.active_edge.is_some()
    }

    fn finite_or_zero(value: f32) -> f32 {
        if value.is_finite() { value } else { 0.0 }
    }

    /// Begin a predictive-back gesture (`onBackStarted`). Duplicate starts
    /// while already active or after retirement are ignored.
    pub(crate) fn on_started(
        &mut self,
        edge: flui_platform::BackGestureEdge,
        touch_x: f32,
        touch_y: f32,
    ) -> Option<flui_platform::BackGestureEvent> {
        if self.retired || self.active_edge.is_some() {
            return None;
        }
        self.active_edge = Some(edge);
        Some(flui_platform::BackGestureEvent::Started {
            edge,
            touch_x: Self::finite_or_zero(touch_x),
            touch_y: Self::finite_or_zero(touch_y),
        })
    }

    /// Update live gesture progress (`onBackProgressed`). Non-finite progress
    /// or progress outside an active gesture is ignored; finite values are
    /// clamped into `0.0..=1.0`, and the gesture keeps the edge from `Started`.
    pub(crate) fn on_progressed(
        &mut self,
        progress: f32,
        _edge: flui_platform::BackGestureEdge,
        touch_x: f32,
        touch_y: f32,
    ) -> Option<flui_platform::BackGestureEvent> {
        let edge = self.active_edge?;
        if self.retired || !progress.is_finite() {
            return None;
        }
        Some(flui_platform::BackGestureEvent::Progressed {
            progress: progress.clamp(0.0, 1.0),
            edge,
            touch_x: Self::finite_or_zero(touch_x),
            touch_y: Self::finite_or_zero(touch_y),
        })
    }

    /// Commit the active gesture (`onBackInvoked`). Returns `Some(Committed)`
    /// when a predictive gesture was active; returns `None` when none was
    /// started so the caller falls back to discrete `back_requested`.
    pub(crate) fn on_committed(&mut self) -> Option<flui_platform::BackGestureEvent> {
        if self.retired || self.active_edge.take().is_none() {
            return None;
        }
        Some(flui_platform::BackGestureEvent::Committed)
    }

    /// Cancel the active gesture (`onBackCancelled`).
    pub(crate) fn on_cancelled(&mut self) -> Option<flui_platform::BackGestureEvent> {
        if self.retired || self.active_edge.take().is_none() {
            return None;
        }
        Some(flui_platform::BackGestureEvent::Cancelled)
    }

    /// Cancel an active gesture on transient detach without retiring permanently.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "called once Android API 34+ OnBackAnimationCallback lands in classes.dex (docs/gaps.md)"
        )
    )]
    pub(crate) fn cancel_if_active(&mut self) -> Option<flui_platform::BackGestureEvent> {
        if self.retired || self.active_edge.take().is_none() {
            return None;
        }
        Some(flui_platform::BackGestureEvent::Cancelled)
    }

    /// Retire permanently; emits `Cancelled` once if retired mid-gesture.
    pub(crate) fn retire(&mut self) -> Option<flui_platform::BackGestureEvent> {
        self.retired = true;
        if self.active_edge.take().is_some() {
            Some(flui_platform::BackGestureEvent::Cancelled)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BackInvokedRegistration, BackRegistrationStep};

    fn reconcile_ok(reg: &mut BackInvokedRegistration) -> BackRegistrationStep {
        let step = reg.plan();
        reg.commit(step);
        step
    }

    #[test]
    fn back_invoked_registration_tracks_handles_back_and_activity_lifetime() {
        let mut reg = BackInvokedRegistration::new(true);
        assert!(!reg.is_registered());
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::NoChange);

        reg.set_wanted(true);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Register);
        assert!(reg.is_registered());
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::NoChange);

        // If registration failed before commit, `plan()` retries `Register`.
        let mut failed = BackInvokedRegistration::new(true);
        failed.set_wanted(true);
        assert_eq!(failed.plan(), BackRegistrationStep::Register);
        assert!(!failed.is_registered());
        assert_eq!(failed.plan(), BackRegistrationStep::Register);

        // Returning to root unregisters so Android runs predictive back-to-home.
        reg.set_wanted(false);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Unregister);
        assert!(!reg.is_registered());

        // Detaching the Activity window unregisters; reattaching re-registers.
        reg.set_wanted(true);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Register);
        reg.set_activity_attached(false);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Unregister);
        assert!(!reg.is_registered());
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::NoChange);

        reg.set_activity_attached(true);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Register);
        assert!(reg.is_registered());

        // Retirement unregisters and ignores subsequent `set_wanted` / `set_activity_attached`.
        reg.retire();
        assert!(reg.is_retired());
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Unregister);
        assert!(!reg.is_registered());
        reg.set_wanted(true);
        reg.set_activity_attached(true);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::NoChange);
    }

    #[test]
    fn predictive_back_state_sanitizes_progress_ordering_and_retirement() {
        use super::PredictiveBackState;
        use flui_platform::{BackGestureEdge, BackGestureEvent};

        let mut state = PredictiveBackState::new();
        // Out-of-order progress/cancel/commit before Started are ignored.
        assert_eq!(
            state.on_progressed(0.5, BackGestureEdge::Left, 10.0, 20.0),
            None
        );
        assert_eq!(state.on_cancelled(), None);
        assert_eq!(state.on_committed(), None);

        // Start sanitizes non-finite touch coordinates.
        assert_eq!(
            state.on_started(BackGestureEdge::Left, f32::NAN, 120.0),
            Some(BackGestureEvent::Started {
                edge: BackGestureEdge::Left,
                touch_x: 0.0,
                touch_y: 120.0,
            })
        );
        assert!(state.is_in_gesture());
        // Duplicate Start is ignored.
        assert_eq!(state.on_started(BackGestureEdge::Right, 0.0, 0.0), None);

        // Non-finite progress is dropped; out-of-range progress is clamped to [0, 1].
        assert_eq!(
            state.on_progressed(f32::INFINITY, BackGestureEdge::Left, 0.0, 0.0),
            None
        );
        assert_eq!(
            state.on_progressed(-0.25, BackGestureEdge::Left, 5.0, 120.0),
            Some(BackGestureEvent::Progressed {
                progress: 0.0,
                edge: BackGestureEdge::Left,
                touch_x: 5.0,
                touch_y: 120.0,
            })
        );
        assert_eq!(
            state.on_progressed(1.75, BackGestureEdge::Left, 50.0, 120.0),
            Some(BackGestureEvent::Progressed {
                progress: 1.0,
                edge: BackGestureEdge::Left,
                touch_x: 50.0,
                touch_y: 120.0,
            })
        );

        // Progress preserves the edge pinned at Started even if a callback reports another edge.
        assert_eq!(
            state.on_progressed(0.5, BackGestureEdge::Right, 20.0, 120.0),
            Some(BackGestureEvent::Progressed {
                progress: 0.5,
                edge: BackGestureEdge::Left,
                touch_x: 20.0,
                touch_y: 120.0,
            })
        );

        // Commit ends the gesture.
        assert_eq!(state.on_committed(), Some(BackGestureEvent::Committed));
        assert!(!state.is_in_gesture());
        assert_eq!(
            state.on_progressed(0.3, BackGestureEdge::Left, 0.0, 0.0),
            None
        );

        // Transient detach cancels an active gesture without retiring the state permanently.
        assert!(
            state
                .on_started(BackGestureEdge::Left, 10.0, 10.0)
                .is_some()
        );
        assert_eq!(state.cancel_if_active(), Some(BackGestureEvent::Cancelled));
        assert_eq!(state.cancel_if_active(), None);

        // Start again and retire mid-gesture -> synthesizes Cancelled once.
        assert!(
            state
                .on_started(BackGestureEdge::Right, 10.0, 10.0)
                .is_some()
        );
        assert_eq!(state.retire(), Some(BackGestureEvent::Cancelled));
        assert_eq!(state.retire(), None);
        assert_eq!(state.on_started(BackGestureEdge::Left, 0.0, 0.0), None);
    }
}
