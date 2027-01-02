//! Open owner-local gesture recognition and event timing.
use crate::containment::keep_first;
use crate::{
    containment::{FirstPanic, caught},
    events::{PointerButton, PointerEvent},
    gesture::{ContactPosition, arena::GestureArenaMember},
    pointer::PointerDispatch,
};
use flui_foundation::PointerGestures;
use flui_foundation::geometry::Offset;
use flui_platform::input::capabilities::PointerKindSet;
use web_time::{Duration, Instant};

/// A recognizer admits Down and receives the remaining pointer stream.
/// Strong ownership lives in widget state; arena and attachments use weak references.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a gesture recognizer",
    label = "missing `impl GestureRecognizer for {Self}`",
    note = "a recognizer implements `GestureRecognizer` (`takes_down`, `gestures`, `add_pointer`, `handle_event`, `cancel`) and its supertrait `GestureArenaMember` (`accept_gesture`, `reject_gesture`), and joins the arena through `ArenaMembership` or `PrimaryContact`"
)]
pub trait GestureRecognizer: GestureArenaMember {
    /// How this recognizer takes the Down `down` carries, judged from the
    /// Down and the recognizer's configuration alone, never its in-flight
    /// state: `None` when it refuses it (a button it has no callback for, a
    /// secondary press it does not handle, a Down without a position),
    /// [`DownTake::Press`] when it contends for the press itself (a tap, a
    /// long press, a hold), [`DownTake::Motion`] when it joins the contact but
    /// claims it only once it moves past its slop (a drag, a scale, a swipe).
    ///
    /// The one answer both questions ask: [`RecognizerSet::dispatch`](super::RecognizerSet::dispatch)
    /// is the gate, offering [`Self::add_pointer`] only a Down this takes, and
    /// a platform asking whether a widget would take a press counts only
    /// `Press` ([`RecognizerSet::claims_press`](super::RecognizerSet::claims_press)).
    /// The built-in recognizers ask it again in `add_pointer`, so a direct call
    /// is gated too; a recognizer need not.
    /// No default: a recognizer that left it out would either take every
    /// press from the platform or none.
    ///
    /// It must be pure: a platform asks it between owner turns, outside the
    /// UI runtime's scope, where no signal can be read or written. Because it
    /// reads configuration, never in-flight state, a Down the recognizer
    /// would still refuse for a moment's reason (a tap already in progress, a
    /// contact its arena membership cannot begin) answers `Press` all the
    /// same: a platform's gesture then stands back from a touch that nobody
    /// takes, the cautious side of the question.
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<DownTake>;
    /// The gestures this recognizer takes that ask more of a pointer than a press, as it is configured, never its
    /// in-flight state: [`PointerGestures::NONE`] where a tap is all of it. An audit of the screen asks it
    /// (`audit.screen`'s `no_alternative`) to find a gesture nothing else does the same as; delivery does not.
    ///
    /// No default, as for [`Self::takes_down`]: a recognizer that left it out would hide its gesture from the audit.
    fn gestures(&self) -> PointerGestures;
    /// Admit a Down, committing membership before invoking user callbacks. A
    /// [`RecognizerSet`](super::RecognizerSet) offers only a Down
    /// [`Self::takes_down`] takes; whether a call made directly is checked
    /// again is the recognizer's choice (the built-in ones check).
    fn add_pointer(&self, down: PointerDispatch<'_>);
    /// Admit the `Start` of a touchpad swipe
    /// ([`TouchpadSwipe`](crate::events::PointerEvent::TouchpadSwipe)), whose
    /// later phases then reach [`Self::handle_event`] and whose contest the
    /// binding keys by the swipe's pointer as it does a contact's. A dispatcher
    /// offers it only to a recognizer whose [`allowed_devices`](Self::allowed_devices)
    /// admit a trackpad. The default admits nothing: a swipe is a gesture of
    /// its own, which no contact recognizer reads as a drag.
    fn add_touchpad_swipe(&self, start: PointerDispatch<'_>) {
        let _ = start;
    }
    /// Process a dispatch in local and root coordinates.
    fn handle_event(&self, dispatch: PointerDispatch<'_>);
    /// Cancel current work; repeated cancellation is idle.
    fn cancel(&self) -> CancelOutcome;
    /// The device kinds whose contacts this recognizer admits (ADR-0208
    /// rule 1). A dispatcher refuses any other Down before
    /// [`Self::add_pointer`]; the full set, the default, admits every device,
    /// one whose kind the platform does not say included.
    fn allowed_devices(&self) -> PointerKindSet {
        PointerKindSet::all()
    }
    /// The pointer frame this recognizer joined
    /// ([`GestureArena::join_pointer_frame`](crate::gesture::arena::GestureArena::join_pointer_frame))
    /// has ended: every event of the frame was delivered, so a recognizer that
    /// measures the relation between contacts settles on all of them now.
    /// Called once per frame however many events joined; the default has
    /// nothing to settle.
    fn pointer_frame_end(&self) {}

    /// Whether this recognizer hears a move that only says where the contact
    /// is for a frame with no new reading
    /// ([`PointerMove::is_repeat`](crate::events::PointerMove::is_repeat)). One
    /// that publishes positions does, and adds nothing of such a move to its
    /// decisions or its velocity. The default answers no: nothing was measured.
    fn follows_frames(&self) -> bool {
        false
    }

    /// Whether a touchpad pan feeds this recognizer (ADR-0251 §2): a
    /// drag-family recognizer that admits a [`Trackpad`](flui_platform::input::pointer::PointerKind::Trackpad)
    /// contact. A listener whose recognizers feed declares so on its pointer
    /// target; the recognizer a scroll view builds for its own touch drag
    /// excludes trackpad contacts and does not.
    fn feeds_scroll_contact(&self) -> bool {
        false
    }
}

/// How a recognizer takes a Down it accepts ([`GestureRecognizer::takes_down`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a recognizer contends for a press either from the Down or once the contact moves: there is no third way"
)]
pub enum DownTake {
    /// It contends for the press itself: a tap, a long press, a hold.
    Press,
    /// It joins the contact but claims it only once it moves past its slop:
    /// a drag, a scale, a swipe.
    Motion,
}

/// [`GestureRecognizer::takes_down`]'s shape test shared by the recognizers
/// that admit only a primary Down with a finite position in both spaces.
pub(crate) fn primary_down_at_a_point(down: PointerDispatch<'_>) -> bool {
    use crate::events::PointerEventExt;
    is_primary_down(down.local)
        && down.local.position().is_some_and(Offset::is_finite)
        && down.global.position().is_some_and(Offset::is_finite)
}

/// Whether a recognizer allowing `devices` admits a contact of `kind`.
pub(crate) fn admits_device(devices: PointerKindSet, kind: crate::events::PointerKind) -> bool {
    devices == PointerKindSet::all() || devices.contains_kind(kind)
}

/// Whether cancellation withdrew active recognition work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CancelOutcome {
    /// No active recognition work remained.
    Idle,
    /// Active recognition work was cancelled.
    Cancelled,
}

/// Cancel every supplied recognizer before resuming the first callback failure.
pub fn cancel_all<'a>(
    recognizers: impl IntoIterator<Item = &'a dyn GestureRecognizer>,
) -> CancelOutcome {
    let incoming_failure = std::thread::panicking();
    if incoming_failure {
        return CancelOutcome::Idle;
    }
    let mut first = FirstPanic::new();
    let mut outcome = CancelOutcome::Idle;
    for recognizer in recognizers {
        let candidate = caught(|| {
            if recognizer.cancel() == CancelOutcome::Cancelled {
                outcome = CancelOutcome::Cancelled;
            }
        });
        keep_first(&mut first, candidate, "recognizer cancellation");
    }
    super::callback_containment::finish_containment(first, incoming_failure);
    outcome
}

pub(crate) fn is_primary_down(event: &PointerEvent) -> bool {
    matches!(event, PointerEvent::Down(data) if data.button() == PointerButton::PRIMARY)
}

/// The pointer kind a sequence is admitted as: its settings profile is the
/// kind's (ADR-0212 §4). An event without one counts as an unknown device.
pub(crate) fn admission_kind(event: &PointerEvent) -> crate::events::PointerKind {
    crate::events::pointer_source(event)
        .map_or(crate::events::PointerKind::Unknown, |pointer| pointer.kind)
}

pub(crate) fn event_time(event: &PointerEvent) -> Option<u64> {
    crate::events::event_time(event).map(flui_platform::EventTime::as_nanos)
}

/// Historical local positions only. Geometry and callbacks still publish the
/// frame's current sample, while the tracker consumes every hardware timestamp.
pub(crate) fn motion_history(
    event: &PointerEvent,
) -> impl Iterator<Item = (Option<u64>, Offset<f64>)> + '_ {
    let samples = match event {
        PointerEvent::Move(movement) => movement.coalesced(),
        _ => &[],
    };
    samples.iter().map(|sample| {
        let position = sample.position.get();
        (
            Some(sample.time.as_nanos()),
            Offset::new(position.x, position.y),
        )
    })
}

/// Where the move `dispatch` carries puts its contact for the frame, in both
/// spaces; `None` for another event.
pub(crate) fn position_in_frame(dispatch: PointerDispatch<'_>) -> Option<ContactPosition> {
    let in_frame = |event: &PointerEvent| match event {
        PointerEvent::Move(movement) => {
            let at = movement.frame_position().get();
            Some(Offset::new(at.x, at.y))
        }
        _ => None,
    };
    Some(ContactPosition {
        local: in_frame(dispatch.local)?,
        global: in_frame(dispatch.global)?,
    })
}

/// Whether `event` is a move that brings a frame's position and no new
/// reading ([`PointerMove::is_repeat`](crate::events::PointerMove::is_repeat)).
pub(crate) fn is_repeated_move(event: &PointerEvent) -> bool {
    matches!(event, PointerEvent::Move(movement) if movement.is_repeat())
}

/// Every measured position in packet order, excluding predictions. Admission
/// must observe excursions even when the frame's current position returns to
/// the contact origin; callbacks still publish the current dispatch.
pub(crate) fn measured_positions(event: &PointerEvent) -> impl Iterator<Item = Offset<f64>> + '_ {
    use crate::events::PointerEventExt;
    motion_history(event)
        .map(|(_, position)| position)
        .chain(event.position())
}

/// A sample's displacement from Down as a slop compares it: the local
/// displacement rescaled to its root-space length.
///
/// Slops are logical pixels of the screen, while `local` lives in the
/// recognizer's hit-test-transformed space; measured there, a tolerance would
/// shrink fourfold inside a 4x zoom. The direction stays the recognizer's own,
/// so an axial slop still reads its local axis; under a similarity transform
/// (zoom, rotation, translation) the result is exact. A transform that
/// collapses the local motion leaves the root displacement itself. Non-finite
/// input stays non-finite, which every tolerance treats as exceeded.
pub(crate) fn slop_travel(local: Offset<f64>, global: Offset<f64>) -> Offset<f64> {
    if !local.is_finite() || !global.is_finite() {
        return Offset::new(f64::INFINITY, f64::INFINITY);
    }
    let local_length = local.dx.hypot(local.dy);
    if local_length == 0.0 {
        return global;
    }
    let global_length = global.dx.hypot(global.dy);
    if !local_length.is_finite() || !global_length.is_finite() {
        return Offset::new(f64::INFINITY, f64::INFINITY);
    }
    // Normalize `local` before scaling by `global_length` so a subnormal
    // `local_length` and a zero axis cannot form `0.0 * Inf = NaN`.
    let result = Offset::new(
        (local.dx / local_length) * global_length,
        (local.dy / local_length) * global_length,
    );
    if result.is_finite() {
        result
    } else {
        Offset::new(f64::INFINITY, f64::INFINITY)
    }
}

/// [`slop_travel`] for each measured sample of `dispatch` from the Down at
/// `local_origin` and `global_origin`, in packet order.
pub(crate) fn measured_travel(
    dispatch: crate::pointer::PointerDispatch<'_>,
    local_origin: Offset<f64>,
    global_origin: Offset<f64>,
) -> impl Iterator<Item = Offset<f64>> {
    measured_positions(dispatch.local)
        .zip(measured_positions(dispatch.global))
        .map(move |(local, global)| slop_travel(local - local_origin, global - global_origin))
}

/// Places device production timestamps on the arena clock.
///
/// Velocity uses sample production time, because queued events can arrive back
/// to back. An unstamped event uses dispatch time. When that dispatch time runs
/// ahead of the stamped timeline, the next stamp reanchors at the last instant;
/// later hardware samples retain their spacing without running backwards.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct EventTimeline {
    anchor: Option<(u64, Instant)>,
    last: Option<Instant>,
    unstamped_ahead: bool,
}

impl EventTimeline {
    pub(crate) fn instant(&mut self, event_nanos: Option<u64>, now: Instant) -> Instant {
        let raw = match (event_nanos, self.anchor) {
            (None, _) => {
                self.unstamped_ahead = true;
                now
            }
            (Some(event_nanos), None) => {
                self.anchor = Some((event_nanos, now));
                self.unstamped_ahead = false;
                now
            }
            (Some(event_nanos), Some((anchor_nanos, anchor))) => {
                let offset = Duration::from_nanos(event_nanos.saturating_sub(anchor_nanos));
                anchor.checked_add(offset).unwrap_or(now)
            }
        };
        let instant = self.last.map_or(raw, |last| last.max(raw));
        if let Some(event_nanos) = event_nanos {
            if self.unstamped_ahead && instant != raw {
                self.anchor = Some((event_nanos, instant));
            }
            self.unstamped_ahead = false;
        }
        self.last = Some(instant);
        instant
    }
}

/// Canonical recognition progress; concrete recognizers may keep richer states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum GestureRecognizerState {
    /// Ready to admit a new sequence.
    #[default]
    Ready,
    /// Current pointer events remain consistent with recognition.
    Possible,
    /// Recognition is impossible until tracked pointers terminate.
    Defunct,
}

#[cfg(test)]
mod event_timeline_tests {
    use super::{EventTimeline, slop_travel};
    use flui_foundation::geometry::Offset;
    use std::time::{Duration, Instant};

    #[test]
    fn slop_travel_avoids_nan_on_subnormal_local_and_zero_axis() {
        let travel = slop_travel(Offset::new(1e-310, 0.0), Offset::new(100.0, 0.0));
        assert!(travel.is_finite(), "expected finite travel, got {travel:?}");
        assert!((travel.dx - 100.0).abs() < 1e-9 && travel.dy == 0.0);

        let non_finite = slop_travel(Offset::new(f64::NAN, 0.0), Offset::new(10.0, 0.0));
        assert!(!non_finite.dx.is_nan() && !non_finite.dy.is_nan());
        assert!(non_finite.dx.is_infinite() && non_finite.dy.is_infinite());
    }

    #[test]
    fn mixed_stamped_and_unstamped_events_stay_monotonic() {
        let start = Instant::now();
        let mut timeline = EventTimeline::default();
        assert_eq!(timeline.instant(Some(0), start), start);
        let unstamped = timeline.instant(None, start + Duration::from_millis(100));
        let stamped = timeline.instant(Some(10_000_000), start + Duration::from_millis(101));
        assert!(
            stamped >= unstamped,
            "{stamped:?} ran back before {unstamped:?}"
        );
        let next = timeline.instant(Some(20_000_000), start + Duration::from_millis(102));
        assert_eq!(
            next - stamped,
            Duration::from_millis(10),
            "the timeline did not collapse"
        );
    }
}
