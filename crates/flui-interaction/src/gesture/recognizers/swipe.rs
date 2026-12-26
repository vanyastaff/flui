//! A discrete swipe along one axis (ADR-0208 §4).
//!
//! The swipe is an axial member of the arena: it claims its contact when the
//! contact crosses the pan slop on its axis, so the ownership table decides
//! between it and an orthogonal drag the way it decides any two axial
//! members. Once it owns the contact, a release fast enough to fling fires
//! [`on_swipe`](SwipeGestureRecognizerBuilder::on_swipe) with the edge the
//! swipe heads towards; a slow release fires nothing.
//!
//! A touchpad swipe of three fingers or more
//! ([`TouchpadSwipe`](crate::events::PointerEvent::TouchpadSwipe)) is followed
//! the same way: its start opens the contact, its travel is the contact's
//! motion and its lift the release, so the same recognizer answers a finger
//! on a screen and fingers on a touchpad, with
//! [`SwipeDetails::kind`] saying which.

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use flui_foundation::geometry::{Axis, Offset};
use flui_platform::input::capabilities::PointerKindSet;

use super::{
    ArenaMembership, CancelOutcome, ContactEnd, GestureRecognizer, PrimaryContact,
    callback_containment::{invoke_callback, retire_callbacks},
    recognizer::{
        EventTimeline, admission_kind, event_time, is_primary_down, motion_history, slop_travel,
    },
};
use crate::gesture::observer::GestureContest;
use crate::{
    events::{PointerEvent, PointerEventExt, PointerKind, SwipeOffset, TouchpadSwipePhase},
    gesture::arena::{GestureArena, GestureArenaMember, MotionRole},
    gesture::settings::GestureSettingsProvider,
    gesture::{Velocity, VelocityTracker, on_rail},
};

/// An edge of the screen or of a region in physical terms: left is left in
/// every reading direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "the four edges of a rectangle")]
pub enum PhysicalEdge {
    /// The left edge.
    Left,
    /// The top edge.
    Top,
    /// The right edge.
    Right,
    /// The bottom edge.
    Bottom,
}

impl PhysicalEdge {
    /// The axis across this edge: a swipe from it or towards it runs along
    /// this axis.
    #[must_use]
    pub const fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Horizontal,
            Self::Top | Self::Bottom => Axis::Vertical,
        }
    }

    /// The edge a motion of `component` along `axis` heads towards.
    fn towards(axis: Axis, component: f64) -> Self {
        match (axis, component >= 0.0) {
            (Axis::Horizontal, true) => Self::Right,
            (Axis::Horizontal, false) => Self::Left,
            (Axis::Vertical, true) => Self::Bottom,
            (Axis::Vertical, false) => Self::Top,
        }
    }

    const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Top => Self::Bottom,
            Self::Right => Self::Left,
            Self::Bottom => Self::Top,
        }
    }
}

/// Where a swipe may start and which way it may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SwipeStart {
    /// Anywhere on the recognizer's region, either way along the axis.
    Anywhere(Axis),
    /// Away from this edge, across it. Attach the recognizer to a region
    /// along the edge: the region decides where the swipe may start, the
    /// recognizer which way it goes.
    FromEdge(PhysicalEdge),
}

impl SwipeStart {
    const fn axis(self) -> Axis {
        match self {
            Self::Anywhere(axis) => axis,
            Self::FromEdge(edge) => edge.axis(),
        }
    }

    /// Whether a swipe heading towards `edge` is one this start admits.
    fn admits(self, edge: PhysicalEdge) -> bool {
        match self {
            Self::Anywhere(_) => true,
            Self::FromEdge(from) => from.opposite() == edge,
        }
    }
}

/// A recognized swipe.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct SwipeDetails {
    /// The edge the swipe heads towards.
    pub towards: PhysicalEdge,
    /// Release velocity along the swipe's axis, within the fling limits.
    pub velocity: Velocity,
    /// Device kind of the contact.
    pub kind: PointerKind,
}

type SwipeCallback = Rc<dyn Fn(SwipeDetails)>;

struct SwipeCallbacks {
    on_swipe: Option<SwipeCallback>,
}

impl Drop for SwipeCallbacks {
    fn drop(&mut self) {
        retire_callbacks!(self; on_swipe);
    }
}

struct SwipeTracking {
    accepted: bool,
    /// The contact crossed the slop on the swipe's axis, the admitted way.
    crossed: bool,
    timeline: EventTimeline,
    velocity: VelocityTracker,
}

enum SwipeState {
    Tracking(Box<SwipeTracking>),
    /// Retained after release when the contact crossed slop with a valid fling
    /// before the arena resolved, so a win delivered on or after `Up` still fires.
    Released {
        entry: crate::gesture::GestureArenaEntry,
        details: SwipeDetails,
    },
}

/// Recognizes a swipe; see the `swipe` module documentation.
pub struct SwipeGestureRecognizer {
    contact: PrimaryContact,
    start: SwipeStart,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
    state: RefCell<Option<SwipeState>>,
    callbacks: SwipeCallbacks,
}

impl std::fmt::Debug for SwipeGestureRecognizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwipeGestureRecognizer")
            .field("start", &self.start)
            .finish_non_exhaustive()
    }
}

/// Construction policy, frozen before the recognizer gains shared ownership.
#[must_use]
pub struct SwipeGestureRecognizerBuilder {
    arena: GestureArena,
    start: SwipeStart,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
    on_swipe: Option<SwipeCallback>,
}

impl std::fmt::Debug for SwipeGestureRecognizerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwipeGestureRecognizerBuilder")
            .field("start", &self.start)
            .finish_non_exhaustive()
    }
}

impl SwipeGestureRecognizerBuilder {
    /// Slops and fling limits, captured by each admitted contact.
    pub fn settings(mut self, settings: impl Into<GestureSettingsProvider>) -> Self {
        self.settings = settings.into();
        self
    }

    /// Admit only contacts of these device kinds (ADR-0208 rule 1).
    pub fn allowed_devices(mut self, devices: PointerKindSet) -> Self {
        self.allowed_devices = devices;
        self
    }

    /// Called once per recognized swipe, at its release.
    pub fn on_swipe(mut self, callback: impl Fn(SwipeDetails) + 'static) -> Self {
        self.on_swipe = Some(Rc::new(callback));
        self
    }

    /// Build an owner-local recognizer.
    pub fn build(self) -> Rc<SwipeGestureRecognizer> {
        Rc::new_cyclic(|this: &Weak<SwipeGestureRecognizer>| {
            let member: Weak<dyn GestureArenaMember> = this.clone();
            SwipeGestureRecognizer {
                contact: PrimaryContact::new(
                    ArenaMembership::new(self.arena, member)
                        .with_motion_role(MotionRole::Axial(self.start.axis())),
                ),
                start: self.start,
                settings: self.settings,
                allowed_devices: self.allowed_devices,
                state: RefCell::new(None),
                callbacks: SwipeCallbacks {
                    on_swipe: self.on_swipe,
                },
            }
        })
    }
}

fn component(offset: Offset<f64>, axis: Axis) -> f64 {
    match axis {
        Axis::Horizontal => offset.dx,
        Axis::Vertical => offset.dy,
    }
}

impl SwipeGestureRecognizer {
    /// Begin construction for swipes that `start` admits.
    pub fn builder(arena: GestureArena, start: SwipeStart) -> SwipeGestureRecognizerBuilder {
        SwipeGestureRecognizerBuilder {
            arena,
            start,
            settings: GestureSettingsProvider::default(),
            allowed_devices: PointerKindSet::all(),
            on_swipe: None,
        }
    }

    /// Where swipes may start and which way they may go.
    #[must_use]
    pub fn start(&self) -> SwipeStart {
        self.start
    }

    fn handle_move(&self, event: &PointerEvent, global: &PointerEvent) {
        let (Some(position), Some(global)) = (event.position(), global.position()) else {
            return;
        };
        self.track(position, global, event_time(event), motion_history(event));
    }

    /// A touchpad swipe's travel since its start, local and root-space: the
    /// fingers are where the start was, moved by the travel, though the
    /// pointer itself stays put.
    fn handle_touchpad_travel(&self, local: SwipeOffset, global: SwipeOffset, stamp: Option<u64>) {
        let Some(snapshot) = self.contact.current() else {
            return;
        };
        self.track(
            snapshot.local + local.get(),
            snapshot.global + global.get(),
            stamp,
            std::iter::empty(),
        );
    }

    /// Follow the contact to `position` (`global` in root space) at `stamp`,
    /// after the readings of `history`, and claim it once it crosses the slop
    /// on the swipe's axis.
    fn track(
        &self,
        position: Offset<f64>,
        global: Offset<f64>,
        stamp: Option<u64>,
        history: impl Iterator<Item = (Option<u64>, Offset<f64>)>,
    ) {
        let Some(snapshot) = self.contact.current() else {
            return;
        };
        if !position.is_finite() || !global.is_finite() {
            self.state.replace(None);
            self.contact.withdraw();
            return;
        }
        let axis = self.start.axis();
        let now = self.contact.arena().sample_now();
        if !self.contact.is_current(snapshot.id) {
            return;
        }
        let claim = {
            let mut state = self.state.borrow_mut();
            let Some(SwipeState::Tracking(tracking)) = state.as_mut() else {
                return;
            };
            for (sample_stamp, sample) in history {
                let time = tracking.timeline.instant(sample_stamp, now);
                tracking.velocity.add_position(time, sample);
            }
            let time = tracking.timeline.instant(stamp, now);
            tracking.velocity.add_position(time, position);
            let travel = component(
                slop_travel(position - snapshot.local, global - snapshot.global),
                axis,
            );
            let slop = match axis {
                Axis::Horizontal => snapshot.settings.pan_slop_horizontal_for(snapshot.kind),
                Axis::Vertical => snapshot.settings.pan_slop_vertical_for(snapshot.kind),
            };
            // Preserve direction sign even when finite coordinate subtraction
            // overflows `f64::MAX` (where `slop_travel` yields `+INFINITY`),
            // while avoiding underflow on subnormal local deltas and ignoring
            // zero-displacement overflow along the perpendicular axis.
            let signed_dir = {
                let local_raw = component(position, axis) - component(snapshot.local, axis);
                let local_dir = if local_raw.is_finite() {
                    local_raw
                } else {
                    component(position, axis) * 0.5 - component(snapshot.local, axis) * 0.5
                };
                if local_dir == 0.0 {
                    let global_raw = component(global, axis) - component(snapshot.global, axis);
                    if global_raw.is_finite() {
                        global_raw
                    } else {
                        component(global, axis) * 0.5 - component(snapshot.global, axis) * 0.5
                    }
                } else {
                    local_dir
                }
            };
            if tracking.crossed || travel.abs() <= slop || signed_dir == 0.0 {
                None
            } else if self.start.admits(PhysicalEdge::towards(axis, signed_dir)) {
                tracking.crossed = true;
                Some(true)
            } else {
                Some(false)
            }
        };
        match claim {
            // The ownership table decides on the displacement since Down.
            Some(true) => {
                let delta = global - snapshot.global;
                let displacement = if delta.is_finite() {
                    delta
                } else {
                    Offset::new(
                        global.dx * 0.5 - snapshot.global.dx * 0.5,
                        global.dy * 0.5 - snapshot.global.dy * 0.5,
                    )
                };
                self.contact.claim_motion(displacement);
            }
            // Heading back into its edge: not this swipe.
            Some(false) => {
                self.state.replace(None);
                self.contact.withdraw();
            }
            None => {}
        }
    }

    fn handle_up(&self, event: &PointerEvent) {
        let Some(snapshot) = self.contact.current() else {
            return;
        };
        let now = self.contact.arena().sample_now();
        if !self.contact.is_current(snapshot.id) {
            return;
        }
        let contact_entry = self.contact.entry();
        let (end, ready, released_entry) = {
            let mut slot = self.state.borrow_mut();
            match slot.take() {
                Some(SwipeState::Tracking(mut tracking)) if tracking.crossed => {
                    let time = tracking.timeline.instant(event_time(event), now);
                    let axis = self.start.axis();
                    let raw = Velocity::new(on_rail(
                        tracking.velocity.velocity_at(time).pixels_per_second,
                        Some(axis),
                    ));
                    let velocity = snapshot.settings.resolve_fling_velocity(snapshot.kind, raw);
                    let along = component(velocity.pixels_per_second, axis);
                    let towards = PhysicalEdge::towards(axis, along);
                    let details =
                        (along != 0.0 && self.start.admits(towards)).then_some(SwipeDetails {
                            towards,
                            velocity,
                            kind: snapshot.kind,
                        });
                    if tracking.accepted {
                        (ContactEnd::Contending, details, None)
                    } else if let (Some(entry), Some(details)) = (contact_entry, details) {
                        let sweep_entry = entry.clone();
                        *slot = Some(SwipeState::Released { entry, details });
                        (ContactEnd::Contending, None, Some(sweep_entry))
                    } else {
                        (ContactEnd::Withdrawn, None, None)
                    }
                }
                Some(SwipeState::Tracking(tracking)) if tracking.accepted => {
                    (ContactEnd::Contending, None, None)
                }
                _ => (ContactEnd::Withdrawn, None, None),
            }
        };
        let mut first = if let Some(entry) = released_entry {
            // Release contact tracking before sweeping a self-driven arena so
            // synchronous `on_swipe` sees `Idle` and can admit a new contact.
            let mut first = crate::containment::caught(|| self.contact.stop_tracking());
            if self.contact.arena().sweep_model() == crate::gesture::arena::SweepModel::SelfDriven {
                crate::containment::keep_first(
                    &mut first,
                    crate::containment::caught(|| entry.sweep()),
                    "swipe released sweep",
                );
            }
            first
        } else {
            crate::containment::caught(|| {
                let _ = self.contact.finish(end);
            })
        };
        if let Some(details) = ready {
            crate::containment::keep_first(
                &mut first,
                crate::containment::caught(|| self.deliver_swipe(details)),
                "swipe delivery",
            );
        }
        super::callback_containment::finish_containment(first, std::thread::panicking());
    }

    fn deliver_swipe(&self, details: SwipeDetails) {
        invoke_callback(
            self.callbacks.on_swipe.clone(),
            || {},
            |callback| {
                callback(details);
            },
        );
    }
}

impl GestureRecognizer for SwipeGestureRecognizer {
    fn allowed_devices(&self) -> PointerKindSet {
        self.allowed_devices
    }

    /// A primary Down, claimed only once the contact moves.
    fn takes_down(
        &self,
        down: crate::pointer::PointerDispatch<'_>,
    ) -> Option<super::recognizer::DownTake> {
        is_primary_down(down.local).then_some(super::recognizer::DownTake::Motion)
    }

    fn add_pointer(&self, down: crate::pointer::PointerDispatch<'_>) {
        if self.takes_down(down).is_some() {
            self.admit(down);
        }
    }

    /// A touchpad swipe is a swipe too: its travel is followed as a
    /// contact's motion would be, and its lift decides as a release does.
    /// Only a swipe that may start anywhere takes one: a touchpad swipe
    /// starts where the cursor rests, not from an edge, so a recognizer
    /// along an edge would answer whatever swipe the cursor sat over.
    fn add_touchpad_swipe(&self, start: crate::pointer::PointerDispatch<'_>) {
        if matches!(self.start, SwipeStart::Anywhere(_))
            && matches!(
                start.local,
                PointerEvent::TouchpadSwipe(swipe) if swipe.phase == TouchpadSwipePhase::Start
            )
        {
            self.admit(start);
        }
    }

    fn handle_event(&self, dispatch: crate::pointer::PointerDispatch<'_>) {
        if !dispatch
            .local
            .pointer_id()
            .is_some_and(|pointer| self.contact.tracks(pointer))
        {
            return;
        }
        match (dispatch.local, dispatch.global) {
            (PointerEvent::Move(_), _) => self.handle_move(dispatch.local, dispatch.global),
            (PointerEvent::Up(_), _) => self.handle_up(dispatch.local),
            (PointerEvent::TouchpadSwipe(local), PointerEvent::TouchpadSwipe(global)) => {
                match (local.phase, global.phase) {
                    (TouchpadSwipePhase::Update(local), TouchpadSwipePhase::Update(global)) => {
                        self.handle_touchpad_travel(local, global, event_time(dispatch.local));
                    }
                    (TouchpadSwipePhase::End, _) => self.handle_up(dispatch.local),
                    (TouchpadSwipePhase::Cancelled, _) => {
                        let _ = self.cancel();
                    }
                    _ => {}
                }
            }
            (PointerEvent::Cancel(_), _) => {
                let _ = self.cancel();
            }
            _ => {}
        }
    }

    fn cancel(&self) -> CancelOutcome {
        let lifted = self.retire_lifted();
        if self.contact.cancel().is_some() || lifted {
            CancelOutcome::Cancelled
        } else {
            CancelOutcome::Idle
        }
    }
}

impl SwipeGestureRecognizer {
    fn retire_lifted(&self) -> bool {
        let lifted = if matches!(*self.state.borrow(), Some(SwipeState::Released { .. })) {
            self.state.replace(None)
        } else {
            None
        };
        if let Some(SwipeState::Released { entry, .. }) = lifted {
            super::callback_containment::withdraw_cancelled(&entry, self.contact.arena());
            return true;
        }
        false
    }

    /// Open the contact a primary Down or a touchpad swipe's start begins.
    fn admit(&self, down: crate::pointer::PointerDispatch<'_>) {
        let Some(position) = down.local.position() else {
            return;
        };
        let kind = admission_kind(down.local);
        let settings = self.settings.snapshot_for(kind);
        let estimator = settings.velocity_estimator();
        let now = self.contact.arena().sample_now();
        let arena = self.contact.arena().clone();
        arena.run_owned_recovery(|recovery| {
            let Ok(id) = self.contact.begin_with_recovery(down, &settings, recovery) else {
                return;
            };
            if !self.contact.is_current(id) {
                return;
            }
            let mut timeline = EventTimeline::default();
            let mut velocity = VelocityTracker::for_gesture(kind, estimator);
            velocity.add_position(timeline.instant(event_time(down.local), now), position);
            let previous =
                self.state
                    .replace(Some(SwipeState::Tracking(Box::new(SwipeTracking {
                        accepted: false,
                        crossed: false,
                        timeline,
                        velocity,
                    }))));
            if let Some(SwipeState::Released { entry, .. }) = previous {
                entry.reject_without_self_with_recovery(recovery);
            }
        });
    }
}

impl GestureArenaMember for SwipeGestureRecognizer {
    fn accept_gesture(&self, contest: GestureContest) {
        let mut ready = None;
        {
            let mut slot = self.state.borrow_mut();
            match slot.as_mut() {
                Some(SwipeState::Tracking(tracking)) if self.contact.tracks_contest(contest) => {
                    tracking.accepted = true;
                }
                Some(SwipeState::Released { entry, .. }) if entry.contest() == contest => {
                    if let Some(SwipeState::Released { details, .. }) = slot.take() {
                        ready = Some(details);
                    }
                }
                _ => {}
            }
        }
        if let Some(details) = ready {
            self.deliver_swipe(details);
        }
    }

    fn reject_gesture(&self, contest: GestureContest) {
        if self.contact.tracks_contest(contest) {
            self.state.replace(None);
            self.contact.withdraw();
        } else {
            let matches_lifted = matches!(
                &*self.state.borrow(),
                Some(SwipeState::Released { entry, .. }) if entry.contest() == contest
            );
            if matches_lifted {
                self.state.replace(None);
            }
        }
    }
}

impl Drop for SwipeGestureRecognizer {
    fn drop(&mut self) {
        if let Some(SwipeState::Released { entry, .. }) = self.state.get_mut().take() {
            entry.withdraw_deferred();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{
        PointerButton, PointerButtons, PointerEvent, PointerMove, PointerPosition, PointerPress,
        PointerRelease, PointerRole, PointerSample, PointerSource,
    };
    use crate::gesture::recognizers::contact::ArenaMembership;
    use crate::ids::PointerId;
    use crate::pointer::PointerDispatch;
    use flui_foundation::geometry::Point;
    use flui_platform::EventTime;
    use std::cell::Cell;

    struct PassiveContender;
    impl GestureArenaMember for PassiveContender {
        fn accept_gesture(&self, _: GestureContest) {}
        fn reject_gesture(&self, _: GestureContest) {}
    }

    fn sample_at(x: f64, y: f64, micros: u64) -> PointerSample {
        PointerSample::new(
            EventTime::from_nanos(micros * 1_000),
            PointerPosition::try_new(Point::new(x, y)).unwrap(),
        )
    }

    #[test]
    fn contending_swipe_winning_arena_sweep_on_up_fires_on_swipe() {
        use crate::gesture::{GestureComposition, GestureDisposition};

        let arena = GestureArena::new();
        let (preferred_arena, fallback_arena) = arena
            .compose(GestureComposition::RequireFailure)
            .expect("compose")
            .into_branches();
        let swiped = Rc::new(Cell::new(0_usize));
        let swiped_cb = Rc::clone(&swiped);
        let swipe =
            SwipeGestureRecognizer::builder(fallback_arena, SwipeStart::Anywhere(Axis::Horizontal))
                .on_swipe(move |_| swiped_cb.set(swiped_cb.get() + 1))
                .build();

        let preferred: Rc<dyn GestureArenaMember> = Rc::new(PassiveContender);
        let preferred_membership = ArenaMembership::new(preferred_arena, Rc::downgrade(&preferred));

        let id = PointerId::try_from(1_u64).unwrap();
        let source = PointerSource::new(id, PointerKind::Touch).with_role(PointerRole::Primary);
        let down = PointerEvent::Down(PointerPress::new(
            source,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            sample_at(10.0, 10.0, 1_000),
        ));
        let preferred_entry = preferred_membership.join(id).expect("preferred joins");
        preferred_entry.hold();
        swipe.add_pointer(PointerDispatch::at_root(&down));
        arena.close(id);

        // Two moves give VelocityTracker >= 3 samples; RequireFailure keeps `swipe`
        // blocked (`state.crossed == true`, `state.accepted == false`) through `Up`!
        for (x, micros) in [(110.0, 10_000), (210.0, 20_000)] {
            let mv = PointerEvent::Move(PointerMove::new(
                source,
                PointerButtons::only(PointerButton::PRIMARY),
                sample_at(x, 10.0, micros),
            ));
            swipe.handle_event(PointerDispatch::at_root(&mv));
        }
        // A second primary Down arriving while the first contact is still active must be ignored
        // without clobbering `SwipeState::Tracking`.
        let id2 = PointerId::try_from(2_u64).unwrap();
        let source2 = PointerSource::new(id2, PointerKind::Touch).with_role(PointerRole::Primary);
        let second_down = PointerEvent::Down(PointerPress::new(
            source2,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            sample_at(15.0, 15.0, 21_000),
        ));
        swipe.add_pointer(PointerDispatch::at_root(&second_down));
        assert!(
            matches!(
                &*swipe.state.borrow(),
                Some(SwipeState::Tracking(tracking)) if !tracking.accepted && tracking.crossed
            ),
            "preferred RequireFailure branch keeps swipe unaccepted before Up and second Down preserves Tracking state"
        );

        let up = PointerEvent::Up(PointerRelease::new(
            source,
            PointerButton::PRIMARY,
            PointerButtons::only(PointerButton::PRIMARY),
            sample_at(260.0, 10.0, 25_000),
        ));
        swipe.handle_event(PointerDispatch::at_root(&up));
        preferred_entry.resolve(GestureDisposition::Rejected);
        preferred_entry.release();
        assert_eq!(
            swiped.get(),
            1,
            "SwipeGestureRecognizer winning the arena on or after Up must invoke on_swipe"
        );
    }
}
