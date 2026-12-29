//! System Back on Android 13 and later: when the window's callback is
//! registered (ADR-0255 decision 3, ADR-0377), and what its calls mean
//! (ADR-0547 §3).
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

use std::collections::VecDeque;

use flui_platform::{BackGestureEdge, BackGestureEvent};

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

/// One call of the callback, as the Java main thread hears it: the four
/// methods of `OnBackAnimationCallback` (API 34), or `Invoked` alone from an
/// `OnBackInvokedCallback` (API 33).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BackCall {
    /// `onBackStarted`: a finger goes in from an edge.
    Started(BackSwipe),
    /// `onBackProgressed`.
    Progressed(BackSwipe),
    /// `onBackCancelled`: the finger went back or let go too early.
    Cancelled,
    /// `onBackInvoked`: Back happens, after a swipe, a button or a key.
    Invoked,
}

/// What a `BackEvent` says, as Android says it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BackSwipe {
    /// `getSwipeEdge`: where the finger came in.
    pub(crate) edge: i32,
    /// `getProgress`: how far the gesture went, 0 to 1.
    pub(crate) progress: f32,
    /// `getTouchX`: the finger, in device pixels. Android 14 counts them from
    /// the screen, a later one may from the window.
    pub(crate) x: f32,
    /// See `x`.
    pub(crate) y: f32,
}

impl BackSwipe {
    /// The edge a finger came in from; `None` for a Back from a button or a
    /// key. A later Android names no edge for one (`EDGE_NONE`); 14 and 15 say
    /// the left edge and the point (0, 0), where no finger goes in.
    fn edge(self) -> Option<BackGestureEdge> {
        #[expect(clippy::float_cmp, reason = "Android writes these very zeros")]
        let is_a_key = [self.x, self.y, self.progress] == [0.0; 3];
        match self.edge {
            0 if !is_a_key => Some(BackGestureEdge::Left),
            1 => Some(BackGestureEdge::Right),
            _ => None,
        }
    }
}

/// The calls that wait for the owner's turn, never more than
/// [`Self::MAX_BACKS`] and a gesture's.
///
/// An owner that is behind is told where the finger is, not where it was: a
/// place replaces the one before it. A gesture that ended before the owner
/// heard of it leaves its outcome alone.
#[derive(Debug, Default)]
pub(crate) struct BackCalls {
    waiting: VecDeque<BackCall>,
    now: Swipe,
}

/// The gesture as the callback hears it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Swipe {
    #[default]
    None,
    GoesOn,
    /// The callback was unregistered under it: Android may still say how it
    /// ends, to a callback registered again.
    CutOff,
}

impl BackCalls {
    /// The most Backs that wait. A user who presses more often than the owner
    /// turns gets no more of them.
    const MAX_BACKS: usize = 64;

    /// Keep `call` for the owner's turn.
    pub(crate) fn push(&mut self, call: BackCall) {
        self.now = match (call, self.now) {
            (BackCall::Started(swipe), _) if swipe.edge().is_some() => Swipe::GoesOn,
            (BackCall::Progressed(_) | BackCall::Cancelled, Swipe::CutOff) => return,
            (BackCall::Invoked, Swipe::CutOff) => {
                self.now = Swipe::None;
                return;
            }
            // A start without an edge is a key's: no page moves until it is let go, and the one
            // that follows a finger already does so still.
            (BackCall::Progressed(_), now) | (BackCall::Started(_), now @ Swipe::GoesOn) => now,
            (BackCall::Started(_) | BackCall::Cancelled | BackCall::Invoked, _) => Swipe::None,
        };
        match call {
            BackCall::Progressed(_) if !self.is_open() => return,
            BackCall::Progressed(_) => {
                self.waiting
                    .pop_back_if(|last| matches!(last, BackCall::Progressed(_)));
            }
            // One whose start still waits here never ended.
            BackCall::Started(_) => self.forget_unheard(),
            // Android 14 may start a gesture before it says that the one
            // before was cancelled, and that ends both.
            BackCall::Cancelled => {
                self.forget_unheard();
                if !self.is_open() {
                    return;
                }
            }
            BackCall::Invoked => {
                self.forget_unheard();
                if self.waiting.len() >= Self::MAX_BACKS {
                    return;
                }
            }
        }
        self.waiting.push_back(call);
    }

    /// The callback is about to be unregistered: the gesture that goes on
    /// ends, whatever Android says of it later.
    pub(crate) fn cut_off(&mut self) {
        if self.now == Swipe::GoesOn {
            self.push(BackCall::Cancelled);
            self.now = Swipe::CutOff;
        }
    }

    /// The next call, the oldest first.
    pub(crate) fn pop(&mut self) -> Option<BackCall> {
        self.waiting.pop_front()
    }

    /// Forget every call that waits.
    pub(crate) fn clear(&mut self) {
        self.waiting.clear();
    }

    fn unheard(&self) -> Option<usize> {
        self.waiting
            .iter()
            .rposition(|call| matches!(call, BackCall::Started(_)))
    }

    /// Whether a gesture may still go on: one whose start waits, or the one
    /// the owner follows, whose end does not wait yet.
    fn is_open(&self) -> bool {
        self.unheard().is_some()
            || !self
                .waiting
                .iter()
                .any(|call| matches!(call, BackCall::Cancelled | BackCall::Invoked))
    }

    /// Drop the gesture whose start still waits.
    fn forget_unheard(&mut self) {
        if let Some(start) = self.unheard() {
            self.waiting.truncate(start);
        }
    }
}

/// What the window's handler is told of a [`BackCall`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum BackDelivery {
    /// A step of a gesture the handler follows.
    Gesture(BackGestureEvent),
    /// Back, with no gesture before it.
    Requested,
}

/// The gesture the window's handler follows (ADR-0547).
///
/// The handler hears balanced gestures: a start, places between 0 and 1 from
/// the edge of the start, and one end. What Android says outside of one, and a
/// number that is none, does not reach it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PredictiveBackState {
    active_edge: Option<BackGestureEdge>,
}

impl PredictiveBackState {
    /// What the handler is told of `call`, in a window of `scale` device
    /// pixels to a logical one.
    pub(crate) fn hear(&mut self, call: BackCall, scale: f64) -> Option<BackDelivery> {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a place on a screen fits an f32"
        )]
        let logical = |device: f32| {
            let logical = (f64::from(device) / scale) as f32;
            if logical.is_finite() { logical } else { 0.0 }
        };
        let event = match call {
            BackCall::Started(swipe) => {
                let edge = swipe.edge().filter(|_| self.active_edge.is_none())?;
                self.active_edge = Some(edge);
                BackGestureEvent::Started {
                    edge,
                    touch_x: logical(swipe.x),
                    touch_y: logical(swipe.y),
                }
            }
            BackCall::Progressed(swipe) => {
                let edge = self.active_edge.filter(|_| swipe.progress.is_finite())?;
                BackGestureEvent::Progressed {
                    progress: swipe.progress.clamp(0.0, 1.0),
                    edge,
                    touch_x: logical(swipe.x),
                    touch_y: logical(swipe.y),
                }
            }
            BackCall::Cancelled => return self.cancel().map(BackDelivery::Gesture),
            BackCall::Invoked => {
                if self.active_edge.take().is_none() {
                    return Some(BackDelivery::Requested);
                }
                BackGestureEvent::Committed
            }
        };
        Some(BackDelivery::Gesture(event))
    }

    /// End the gesture there is without a Back: the window goes away under it.
    pub(crate) fn cancel(&mut self) -> Option<BackGestureEvent> {
        self.active_edge.take().map(|_| BackGestureEvent::Cancelled)
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::{BackGestureEdge, BackGestureEvent};

    use super::{
        BackCall, BackCalls, BackDelivery, BackInvokedRegistration, BackRegistrationStep,
        BackSwipe, PredictiveBackState,
    };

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

    const LEFT: BackSwipe = BackSwipe {
        edge: 0,
        progress: 0.0,
        x: 2.0,
        y: 240.0,
    };

    fn at(progress: f32) -> BackCall {
        BackCall::Progressed(BackSwipe { progress, ..LEFT })
    }

    fn told(state: &mut PredictiveBackState, call: BackCall) -> Option<BackGestureEvent> {
        match state.hear(call, 2.0) {
            Some(BackDelivery::Gesture(event)) => Some(event),
            Some(BackDelivery::Requested) => panic!("{call:?} is no Back of its own"),
            None => None,
        }
    }

    #[test]
    fn the_handler_hears_balanced_gestures_in_logical_pixels() {
        let mut state = PredictiveBackState::default();
        assert_eq!(told(&mut state, at(0.5)), None, "nothing started");
        assert_eq!(told(&mut state, BackCall::Cancelled), None);

        let start = BackCall::Started(BackSwipe {
            x: f32::NAN,
            y: 240.0,
            ..LEFT
        });
        assert_eq!(
            told(&mut state, start),
            Some(BackGestureEvent::Started {
                edge: BackGestureEdge::Left,
                touch_x: 0.0,
                touch_y: 120.0,
            })
        );
        assert_eq!(told(&mut state, start), None, "it goes on already");
        assert_eq!(told(&mut state, at(f32::INFINITY)), None);
        for (said, progress) in [(-0.25, 0.0), (0.5, 0.5), (1.75, 1.0)] {
            let from_the_right = BackSwipe {
                edge: 1,
                progress: said,
                x: 40.0,
                y: 240.0,
            };
            assert_eq!(
                told(&mut state, BackCall::Progressed(from_the_right)),
                Some(BackGestureEvent::Progressed {
                    progress,
                    edge: BackGestureEdge::Left,
                    touch_x: 20.0,
                    touch_y: 120.0,
                }),
                "{said}: from the edge it started at"
            );
        }
        assert_eq!(
            told(&mut state, BackCall::Invoked),
            Some(BackGestureEvent::Committed)
        );
        assert_eq!(told(&mut state, at(0.3)), None, "it is over");

        assert!(told(&mut state, start).is_some());
        assert_eq!(
            told(&mut state, BackCall::Cancelled),
            Some(BackGestureEvent::Cancelled)
        );
        assert!(told(&mut state, start).is_some());
        assert_eq!(state.cancel(), Some(BackGestureEvent::Cancelled));
        assert_eq!(state.cancel(), None);
    }

    /// A button or a key gives no edge to draw a gesture from, and an Android before 14
    /// says nothing but the Back itself.
    #[test]
    fn a_back_that_is_no_swipe_is_a_request() {
        let mut state = PredictiveBackState::default();
        let on_android_14 = BackSwipe {
            x: 0.0,
            y: 0.0,
            ..LEFT
        };
        let later = BackSwipe {
            edge: 2,
            x: f32::NAN,
            y: f32::NAN,
            ..LEFT
        };
        for pressed in [on_android_14, later] {
            assert_eq!(state.hear(BackCall::Started(pressed), 1.0), None);
            assert_eq!(state.hear(BackCall::Progressed(pressed), 1.0), None);
            assert_eq!(
                state.hear(BackCall::Invoked, 1.0),
                Some(BackDelivery::Requested)
            );
        }
    }

    fn waiting(calls: impl IntoIterator<Item = BackCall>) -> Vec<BackCall> {
        let mut line = BackCalls::default();
        calls.into_iter().for_each(|call| line.push(call));
        std::iter::from_fn(|| line.pop()).collect()
    }

    /// The owner that is behind follows the finger, not its trace.
    #[test]
    fn an_owner_that_is_behind_hears_the_last_place_of_the_finger() {
        let start = BackCall::Started(LEFT);
        assert_eq!(
            waiting([start, at(0.1), at(0.2), at(0.3)]),
            [start, at(0.3)]
        );
        assert_eq!(
            waiting([at(0.1), at(0.2), BackCall::Cancelled, start, at(0.1)]),
            [at(0.2), BackCall::Cancelled, start, at(0.1)],
            "each gesture has its own place"
        );
    }

    #[test]
    fn a_gesture_that_ended_unheard_leaves_its_outcome() {
        use BackCall::{Cancelled, Invoked};
        let start = BackCall::Started(LEFT);
        assert_eq!(waiting([start, at(0.4), Cancelled]), [Cancelled]);
        assert_eq!(waiting([start, at(0.4), Invoked]), [Invoked]);
        assert_eq!(
            waiting([at(0.4), Invoked, start, Cancelled, start, Invoked]),
            [at(0.4), Invoked, Invoked],
            "the one the owner follows ends, and one Back comes after it"
        );
        assert_eq!(
            waiting([at(0.4), start, at(0.0), Cancelled]),
            [at(0.4), Cancelled],
            "Android 14 says late that the first was cancelled"
        );
        assert_eq!(waiting([start, at(0.4), start]), [start], "a lost end");
    }

    /// Android may say how a gesture ended to a callback that was unregistered under it
    /// and registered again: the page went back already, and no Back comes of it.
    #[test]
    fn a_gesture_cut_off_by_unregistering_is_over() {
        use BackCall::{Cancelled, Invoked, Started};
        let mut line = BackCalls::default();
        let heard = |line: &mut BackCalls, calls: &[BackCall]| -> Vec<BackCall> {
            for call in calls {
                line.push(*call);
            }
            std::iter::from_fn(|| line.pop()).collect()
        };
        let start = Started(LEFT);
        assert_eq!(heard(&mut line, &[start, at(0.2)]), [start, at(0.2)]);
        line.cut_off();
        assert_eq!(heard(&mut line, &[at(0.3), Cancelled]), [Cancelled]);
        assert_eq!(heard(&mut line, &[at(0.4), Invoked]), []);
        assert_eq!(heard(&mut line, &[start, Invoked]), [Invoked], "the next");
        line.cut_off();
        assert_eq!(heard(&mut line, &[Invoked]), [Invoked], "none went on");
        let key = Started(BackSwipe { edge: 2, ..LEFT });
        assert_eq!(heard(&mut line, &[key]), [key]);
        line.cut_off();
        assert_eq!(
            heard(&mut line, &[Invoked]),
            [Invoked],
            "a key moves no page"
        );
        assert_eq!(heard(&mut line, &[start, key]), [key]);
        assert_eq!(heard(&mut line, &[start]), [start]);
        assert_eq!(heard(&mut line, &[key]), [key]);
        line.cut_off();
        assert_eq!(
            heard(&mut line, &[]),
            [BackCall::Cancelled],
            "a key pressed under the finger does not end its gesture"
        );
    }

    /// The line does not grow with a user who presses on, nor with a system that
    /// calls out of order.
    #[test]
    fn only_so_many_backs_wait() {
        use BackCall::{Cancelled, Invoked, Started};
        let most = BackCalls::MAX_BACKS;
        let many = std::iter::repeat_n(Invoked, 3 * most);
        assert_eq!(waiting(many.clone()).len(), most);
        let then = waiting(many.chain([Started(LEFT), at(0.1)]));
        assert_eq!(then.len(), most + 2);
        let endless = [Cancelled, at(0.1)].into_iter().cycle().take(most);
        assert_eq!(waiting(endless), [Cancelled], "no gesture is there to end");
        let mut line = BackCalls::default();
        line.push(Invoked);
        line.clear();
        assert_eq!(line.pop(), None, "the window ended");
    }
}
