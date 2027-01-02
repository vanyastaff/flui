//! A mounted [`Scrollable`](super::Scrollable)'s place in the nested scroll
//! channel (ADR-0209): the leaf that dispatches its own deltas, the
//! participant that takes remainders and fling residuals of the scrollables
//! inside it, and the runner of its own animations.
//!
//! The owner is `Rc` with `Cell` state. Unmounting, or a change of
//! controller, axis, orientation, overscroll behavior or parent chain,
//! retires it; a retirement on the same position hands the contact, the run
//! and the sequences in progress to the successor, so the motion goes on. A
//! new physics or snap policy is taken in place and shapes the next step
//! and release: a build that allocates its physics every time keeps its
//! owner, and the stops of a sheet change without cutting its drag or its
//! settle short. Animation continuations hold the owner that drives their
//! run weakly and check that their own run is still the current one.
//!
//! # Failure custody
//!
//! Every entry point owns one [`FirstPanic`]: a participant that panics
//! while it is told about a sequence never skips the owner's own
//! bookkeeping (a run attached, a sequence ended). The first failure resumes
//! once the entry point's work is done (ADR-0127).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_animation::{Animation, AnimationController, AnimationRunFuture, Simulation, TickDemand};
use flui_animation::{
    BoundedFrictionSimulation, SimulationBounds, SpringDescription, SpringSimulation,
};
use flui_foundation::InputSequenceId;
use flui_foundation::geometry::{Axis, DevicePixelRatio, Point, Vec2};
use flui_foundation::panic::FirstPanic;
use flui_interaction::gesture::GestureSettingsProvider;
use flui_interaction::gesture::{HoldEnd, RemainderHandoff};
use flui_layer::PathTrack;
use flui_platform::input::keyboard::Code;
use flui_platform::input::pointer::{DeviceId, PointerKind};
use flui_rendering::view::{OffsetWriteCause, ScrollOffsetWriter, ScrollPosition};
use flui_scheduler::PostFrameHandle;
use flui_semantics::ActionOutcome;

use super::item_step::ItemStep;
use super::nested::presentation_device_pixel_ratio;
use super::nested::{
    Acceptance, ChainNode, Handoff, OverscrollBehavior, Participant, PlaneSource, ScrollCause,
    ScrollDevice, ScrollEndReason, ScrollSequence, ScrollStep, SequenceSource, SnapPolicy,
    SnapTravel, WheelRest,
};
use super::run_path::{next_frame_at, path_of, shown_late};
use super::scroll_activity::ScrollActivity;
use super::scroll_controller::PendingScrollCommand;
use super::scroll_physics::rest_slop;
use super::way::{Way, holds, is_in_step};
use super::{ScrollController, ScrollMetrics, SharedScrollPhysics};
use flui_interaction::drag::DragIdentity;

/// How many commands one service of an owner's command slot carries out
/// before a request that keeps requesting waits for the next notification.
const DEFERRED_ROUNDS: u32 = 8;

/// A shared snap policy, compared by identity like [`SharedScrollPhysics`].
pub type SharedSnapPolicy = Rc<dyn SnapPolicy>;

/// What every owner a [`Scrollable`](super::Scrollable) state creates
/// shares with the others: what it reads from the state's lifecycle (the
/// arena that issues sequence ids, the gesture presets that pick the
/// remainder rule, the frame to wait for) and the activity it reports.
#[derive(Default)]
pub(crate) struct OwnerEnv {
    pub(crate) sequences: SequenceSource,
    pub(crate) settings: RefCell<GestureSettingsProvider>,
    /// Told of every offset change the owner makes, with its cause: an
    /// [`AnchoredDrag`](super::AnchoredDrag) tracks its anchors through it.
    pub(crate) motion: RefCell<Option<MotionHook>>,
    /// The scrollable's own plane: the presentation, whose device pixel
    /// ratio a settle the channel starts on this owner reads, and its box.
    pub(crate) plane: PlaneSource,
    /// The scrollable's post-frame capability, the one copy of it, which
    /// its state sets in `did_change_dependencies`: the frame a key, a wheel
    /// pulse or a move that starts no run waits for before its activity
    /// ends, and the flush a swapped-in position reports its extents with.
    /// None outside a binding, where such an activity ends at once.
    pub(crate) post_frame: RefCell<Option<PostFrameHandle>>,
    /// What the owners report of the scroll on the scrollable's position,
    /// and the direction the user last scrolled it in: an owner that
    /// replaces another keeps it.
    pub(crate) activity: ScrollActivity,
    /// The scrollable's slot of the owner that serves it now, which its
    /// state holds and replaces: a step's deferred end asks that owner, not
    /// the one that took the step, whether the scroll rests. Weak, since
    /// every owner holds this environment.
    pub(crate) serving: Weak<RefCell<Option<Rc<ScrollOwner>>>>,
}

impl OwnerEnv {
    /// Whether the owner that serves `position` now rests. An owner replaced
    /// on the same position handed its contact and its run to its successor,
    /// and the fling controller is the scrollable's, shared by both. With no
    /// owner serving `position` (the controller was swapped, the state
    /// disposed) the scroll is not this scrollable's to end: the swap and
    /// the disposal ended it themselves.
    fn serving_rests(&self, position: &ScrollPosition) -> bool {
        let Some(slot) = self.serving.upgrade() else {
            return false;
        };
        let owner: Option<Rc<ScrollOwner>> = slot.borrow().clone();
        owner.is_some_and(|owner| owner.controller.position().ptr_eq(position) && owner.rests())
    }
}

/// Asks the owner that serves a scrollable now when its run wants the next tick: the controller of the
/// runs outlives an owner.
pub(crate) struct RunDemand(pub(crate) Weak<RefCell<Option<Rc<ScrollOwner>>>>);

impl TickDemand for RunDemand {
    fn next_tick_at(&self) -> Option<Duration> {
        let slot = self.0.upgrade()?;
        let owner = slot.borrow().clone()?;
        owner.next_tick_at()
    }
}

/// Hears an owner move its offset `from` one value `to` another, for `cause`.
pub(crate) type MotionHook = Rc<dyn Fn(f64, f64, ScrollCause)>;

/// Where `snap` rests a release from `metrics` at `velocity` of a scroll that
/// began at `origin`, within the extents ([`within_range`]).
pub(crate) fn snap_target(
    snap: &dyn SnapPolicy,
    metrics: &ScrollMetrics,
    velocity: f64,
    origin: f64,
) -> f64 {
    within_range(metrics, snap.target_from(metrics, velocity, origin))
}

/// The offset nearest to the `target` of a snap policy within the extents: a
/// target that is not finite is replaced by the extent it points past, with a
/// diagnostic.
pub(super) fn within_range(metrics: &ScrollMetrics, target: f64) -> f64 {
    if target.is_finite() {
        metrics
            .ordered_extents()
            .map_or(target, |(min, max)| target.clamp(min, max))
    } else {
        tracing::warn!(
            target,
            "a snap policy chose a target that is not finite; clamped"
        );
        if target > 0.0 {
            metrics.max_scroll_extent
        } else {
            metrics.min_scroll_extent
        }
    }
}

/// The speed, logical px/s, a coast passes its target at: a third of a pixel
/// a frame. Friction that comes to rest on the target creeps up to it for
/// seconds.
const COAST_ARRIVAL: f64 = 20.0;

/// The friction that carries `velocity` from `metrics` to `target` and stops
/// on it; none where the target is behind, or the release too slow to pass it.
fn coast(metrics: &ScrollMetrics, target: f64, velocity: f64) -> Option<BoundedFrictionSimulation> {
    let distance = target - metrics.pixels;
    let spare = velocity.abs() - COAST_ARRIVAL;
    if distance * velocity.signum() <= 0.0 || spare <= 0.0 {
        return None;
    }
    // Friction loses speed in proportion to the way it covers, so this drag
    // leaves the arrival's speed at the target.
    let drag = (-spare / distance.abs()).exp();
    let bounds =
        SimulationBounds::try_new(metrics.pixels.min(target), metrics.pixels.max(target)).ok()?;
    BoundedFrictionSimulation::try_new(
        drag,
        metrics.pixels,
        velocity,
        bounds,
        metrics.ballistic_tolerance(),
    )
    .ok()
}

/// The spring a snap settles on `target` with, from `metrics` at
/// `velocity`; none when it is already there or the values admit no spring.
pub(crate) fn settle_spring(
    metrics: &ScrollMetrics,
    target: f64,
    velocity: f64,
) -> Option<SpringSimulation> {
    if !target.is_finite() || target == metrics.pixels {
        return None;
    }
    let spring = SpringDescription::with_damping_ratio(0.5, 100.0, 1.1).ok()?;
    SpringSimulation::try_new(
        spring,
        metrics.pixels,
        target,
        velocity,
        metrics.ballistic_tolerance(),
    )
    .ok()
}

/// The configuration an owner is created for; a different one retires it,
/// except for the snap policy, which the owner takes in place.
pub(crate) struct OwnerConfig {
    pub(crate) controller: ScrollController,
    pub(crate) fling: AnimationController,
    pub(crate) physics: SharedScrollPhysics,
    pub(crate) snap: Option<SharedSnapPolicy>,
    pub(crate) axis: Axis,
    pub(crate) reversed: bool,
    pub(crate) overscroll: OverscrollBehavior,
    pub(crate) parent: Option<Rc<ChainNode>>,
}

/// One animation run of the owner's controller, and the cause its deltas
/// carry. Identity, not the run generation, tells a continuation whether it
/// is still current.
struct RunTag {
    /// The owner that drives the run now: the one that started it, or the
    /// successor a rebuild handed it to.
    owner: RefCell<Weak<ScrollOwner>>,
    cause: ScrollCause,
    /// The controller value of the previous tick.
    last: Cell<f64>,
    /// The length of the viewport its values are offsets in. In one of another length the leaf moves by
    /// what they are there ([`ScrollPosition::offset_from_viewport`]).
    viewport: f64,
    course: Course,
}

/// Where a run takes the leaf.
enum Course {
    /// To an offset: a wheel's easing, a programmatic animation.
    To(ScrollRun),
    /// Where a release (a fling, a snap, a settle) comes to rest.
    Release(Release),
}

/// A run to an offset.
struct ScrollRun {
    /// The value the run ends with, an offset of the viewport it started in.
    last: f64,
    /// The way the leaf goes, in a viewport this long.
    way: Cell<(Way, f64)>,
}

impl RunTag {
    /// What a release's run was built from; `None` for any other run.
    fn release(&self) -> Option<&Release> {
        match &self.course {
            Course::Release(release) => Some(release),
            Course::To(_) => None,
        }
    }
}

/// What a release's run was built from, and the one source a rebuild reads.
/// A change of the content extents under the run (a lazy list measuring its
/// rows, an item resizing) rebuilds it from where the offset is, so it rests
/// on the extents the content has now instead of where the old ones put it,
/// in the same mode and with the same physics: a physics or snap policy a
/// rebuild of the scrollable installed since shapes the next release, not
/// this one.
struct Release {
    /// The extents the run was built for.
    extents: (f64, f64),
    /// Whether those extents end short of the target of the settle, which stops at their end.
    is_cut_short: bool,
    /// How far the leaf lags the run's own value: what participants took of
    /// its steps. A run that rests at its edge in its own value rests there
    /// for the chain once the lag is added back.
    deflected: Cell<f64>,
    mode: ReleaseMode,
    device_pixel_ratio: DevicePixelRatio,
}

/// How a release comes to rest.
#[derive(Clone)]
enum ReleaseMode {
    /// The ballistic simulation of the physics the release started under.
    Physics(SharedScrollPhysics),
    /// A settle on the snap policy's target as the release chose it, in a viewport this long, clamped to
    /// the extents the run is built for.
    Snap {
        target: f64,
        viewport: f64,
        travel: SnapTravel,
    },
}

/// What a run [`ScrollOwner::start_release`] starts carries on.
enum ReleaseStart {
    /// A release of the user's scroll: a drag let go, a lifted press, a
    /// key's or a move's settle, a fling handed up the chain. It comes to
    /// rest in the mode the current snap policy, or its absence, and the
    /// physics choose, and a velocity of its own is the user's.
    Release,
    /// A release run rebuilt for new extents, in the mode its release
    /// started in: its velocity is the run's own, not the user's.
    Rebuild(ReleaseMode),
}

impl RunTag {
    fn new(
        owner: Weak<ScrollOwner>,
        cause: ScrollCause,
        start: f64,
        viewport: f64,
        course: Course,
    ) -> Self {
        Self {
            owner: RefCell::new(owner),
            cause,
            last: Cell::new(start),
            viewport,
            course,
        }
    }

    /// The offset the run goes to and the length of the viewport it is an offset in; `None` for a fling,
    /// whose end its physics finds.
    fn aim(&self) -> Option<(f64, f64)> {
        match &self.course {
            Course::To(scroll_run) => {
                let (way, viewport) = scroll_run.way.get();
                Some((way.end(), viewport))
            }
            Course::Release(release) => match release.mode {
                ReleaseMode::Snap {
                    target, viewport, ..
                } => Some((target, viewport)),
                ReleaseMode::Physics(_) => None,
            },
        }
    }

    /// Whether the run, as the leaf and the participants shared it, reached
    /// `edge` from where the leaf stands: within half a device pixel, the
    /// slop a ballistic run rests within (ADR-0415 §5), however long the list.
    fn reached(&self, pixels: f64, edge: f64, device_pixel_ratio: DevicePixelRatio) -> bool {
        let taken = self
            .release()
            .map_or(0.0, |release| release.deflected.get());
        (pixels + taken - edge).abs() <= rest_slop(device_pixel_ratio)
    }
}

/// The sequence the owner's animation and contactless steps belong to, and
/// its position in that sequence's chain.
struct Driving {
    sequence: Rc<ScrollSequence>,
    position: usize,
    run: Option<Rc<RunTag>>,
}

/// What becomes of the hold of a contact as its owner closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holding {
    /// The contact went to a successor on the same position, which ends the hold.
    GoesOn,
    /// No owner serves the contact any more.
    Ends,
}

/// What starting a release's run came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunStart {
    /// A run of the release's sequence moves the offset.
    Running,
    /// Nothing to run: the offset rests where it is.
    Rest,
    /// Reentrant user code (a physics, an activity listener) moved the
    /// offset, retired the owner or started motion of its own while the run
    /// was being started: the release starts nothing.
    TakenOver,
}

/// What a release hands up the chain once its run rests at an extent:
/// the residual velocity, that extent, and the release's pixel ratio.
#[derive(Clone, Copy)]
struct Residual {
    velocity: f64,
    edge: f64,
    device_pixel_ratio: DevicePixelRatio,
}

/// Where a leaf stood as its position last notified, in a viewport of some length.
struct NotifiedPosition {
    metrics: ScrollMetrics,
    snap: Option<SharedSnapPolicy>,
}

/// See the [module](self) documentation.
pub(crate) struct ScrollOwner {
    /// This owner, for the runs it starts.
    this: Weak<ScrollOwner>,
    controller: ScrollController,
    fling: AnimationController,
    /// Read at each step and release, never held across the policy's call:
    /// a rebuild with another physics value takes it in place.
    physics: RefCell<SharedScrollPhysics>,
    /// Read at each release, never held across the policy's call.
    snap: RefCell<Option<SharedSnapPolicy>>,
    axis: Axis,
    reversed: bool,
    overscroll: OverscrollBehavior,
    node: Rc<ChainNode>,
    env: Rc<OwnerEnv>,
    alive: Cell<bool>,
    /// Passes of the channel through this owner in progress (ADR-0209 §3):
    /// while nonzero, a programmatic request on its controller waits in the
    /// controller's command slot and user input dispatched from inside is
    /// refused.
    passes: Cell<u32>,
    /// The slot is being serviced: a request the service makes waits for
    /// the same loop.
    servicing: Cell<bool>,
    /// A release run is being rebuilt for new extents: user code the
    /// rebuild calls (a physics, an activity listener) that notifies the
    /// position starts no second rebuild under it.
    rebuilding: Cell<bool>,
    /// The live contact sequence: from a hold or a drag start until the
    /// contact lifts.
    contact: RefCell<Option<Rc<ScrollSequence>>>,
    /// Where the offset stood when the contact sequence began, for the snap
    /// policy at its release.
    contact_origin: Cell<Option<(InputSequenceId, f64)>>,
    /// The frame the user last moved this leaf after ([`AnimationController::frame`]): the next one
    /// shows that move.
    moved_after: Cell<Option<u64>>,
    driving: RefCell<Option<Driving>>,
    /// The offset and the extents the position last notified with, and the snap policy it was placed
    /// under, which tell whether new extents
    /// moved what this leaf rests on ([`settle_at_new_extents`](Self::settle_at_new_extents)).
    notified_position: Cell<Option<NotifiedPosition>>,
    /// The key that holds the keyboard sequence open.
    keyboard: RefCell<Option<KeyHold>>,
    /// The drag autoscrolling this leaf, and the sequence its frames step.
    autoscroll: RefCell<Option<(DragIdentity, Rc<ScrollSequence>)>>,
}

/// The key whose press began a keyboard sequence; its repeats continue the
/// sequence and its release ends it.
#[derive(Clone)]
struct KeyHold {
    code: Code,
    sequence: Rc<ScrollSequence>,
}

impl std::fmt::Debug for ScrollOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollOwner")
            .field("axis", &self.axis)
            .field("reversed", &self.reversed)
            .field("alive", &self.alive.get())
            .finish_non_exhaustive()
    }
}

impl ScrollOwner {
    pub(crate) fn new(config: OwnerConfig, env: Rc<OwnerEnv>) -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            node: Rc::new(ChainNode::new(
                Participant::Scrollable(this.clone()),
                config.parent,
                env.plane.clone(),
            )),
            controller: config.controller,
            fling: config.fling,
            physics: RefCell::new(config.physics),
            snap: RefCell::new(config.snap),
            axis: config.axis,
            reversed: config.reversed,
            overscroll: config.overscroll,
            env,
            alive: Cell::new(true),
            passes: Cell::new(0),
            servicing: Cell::new(false),
            rebuilding: Cell::new(false),
            contact: RefCell::new(None),
            contact_origin: Cell::new(None),
            moved_after: Cell::new(None),
            driving: RefCell::new(None),
            notified_position: Cell::new(None),
            keyboard: RefCell::new(None),
            autoscroll: RefCell::new(None),
        })
    }

    /// Whether this owner was created for `config`. The physics and the
    /// snap policy are not part of it: the owner takes them in place.
    pub(crate) fn serves(&self, config: &OwnerConfig) -> bool {
        self.alive.get()
            && self
                .controller
                .position()
                .ptr_eq(&config.controller.position())
            && self.axis == config.axis
            && self.reversed == config.reversed
            && self.overscroll == config.overscroll
            && self.node.has_parent(config.parent.as_ref())
    }

    pub(crate) fn node(&self) -> &Rc<ChainNode> {
        &self.node
    }

    /// Settle the next release through `snap`; a run in progress keeps the
    /// target it was started for.
    pub(crate) fn set_snap(&self, snap: Option<SharedSnapPolicy>) {
        let outgoing = self.snap.replace(snap);
        // A user policy's destructor runs with no borrow held.
        drop(outgoing);
    }

    pub(crate) fn snap(&self) -> Option<SharedSnapPolicy> {
        self.snap.borrow().clone()
    }

    /// Bound the next step and shape the next release with `physics`; a
    /// run in progress keeps the simulation it was started with.
    pub(crate) fn set_physics(&self, physics: SharedScrollPhysics) {
        if Rc::ptr_eq(&self.physics.borrow(), &physics) {
            return;
        }
        let outgoing = self.physics.replace(physics);
        // A user physics' destructor runs with no borrow held.
        drop(outgoing);
    }

    fn physics(&self) -> SharedScrollPhysics {
        self.physics.borrow().clone()
    }

    /// Move the offset to `pixels` for `cause`, and tell the motion hook.
    fn publish(&self, pixels: f64, cause: ScrollCause) {
        self.publish_along(pixels, None, cause);
    }

    /// [`publish`](Self::publish) a step of a run that goes on along `path` from there.
    fn publish_along(&self, pixels: f64, path: Option<PathTrack>, cause: ScrollCause) {
        if cause == ScrollCause::UserInput {
            self.moved_after.set(self.fling.frame());
        }
        let from = self.controller.pixels();
        self.controller
            .writer()
            .set_pixels_along(pixels, path, cause.offset_write());
        let to = self.controller.pixels();
        if from == to {
            return;
        }
        let hook = self.env.motion.borrow().clone();
        if let Some(hook) = hook {
            hook(from, to, cause);
        }
    }

    pub(crate) fn overscroll(&self) -> OverscrollBehavior {
        self.overscroll
    }

    pub(crate) fn axis(&self) -> Axis {
        self.axis
    }

    pub(crate) fn controller(&self) -> &ScrollController {
        &self.controller
    }

    /// The writer of the position this owner moves.
    pub(crate) fn writer(&self) -> &ScrollOffsetWriter {
        self.controller.writer()
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.alive.get()
    }

    /// The device pixel ratio of the presentation this owner scrolls in.
    fn device_pixel_ratio(&self) -> DevicePixelRatio {
        presentation_device_pixel_ratio(self.env.plane.pipeline().as_ref())
    }

    /// A pass of the channel through this owner begins.
    pub(crate) fn enter_pass(&self) {
        self.passes.set(self.passes.get().saturating_add(1));
    }

    /// A pass of the channel through this owner returned.
    pub(crate) fn leave_pass(&self) {
        self.passes.set(self.passes.get().saturating_sub(1));
    }

    /// Whether a pass of the channel through this owner runs now.
    pub(crate) fn in_pass(&self) -> bool {
        self.passes.get() > 0
    }

    /// Run `body` as a pass through this owner alone: a participant this
    /// owner is behind (an `AnchoredDrag` as an ancestor) runs inside the
    /// pass of a chain this owner is not a link of.
    pub(crate) fn within_pass<R>(
        self: &Rc<Self>,
        failure: &mut FirstPanic,
        body: impl FnOnce(&mut FirstPanic) -> R,
    ) -> R {
        struct Leave<'a>(&'a ScrollOwner);
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                self.0.leave_pass();
            }
        }
        self.enter_pass();
        let result = {
            let _leave = Leave(self);
            body(failure)
        };
        self.service_deferred(failure);
        result
    }

    /// Whether user input dispatched into this owner now must be refused:
    /// it came from inside a pass through it, which it would re-enter.
    fn refused(&self) -> bool {
        if !self.in_pass() {
            return false;
        }
        tracing::error!(
            "user input was dispatched from inside a scroll pass into the chain that runs it; \
             refused"
        );
        true
    }

    /// Service what the controller's command slot holds, once no pass
    /// through this owner runs: a jump, an animation or a cancel requested
    /// during one. A request the service itself makes (a listener that
    /// jumps on every change) is serviced by the same loop, up to
    /// [`DEFERRED_ROUNDS`] commands; past that the latest waits in the slot
    /// for the next notification, with a diagnostic, and is never dropped.
    pub(crate) fn service_deferred(self: &Rc<Self>, failure: &mut FirstPanic) {
        if !self.alive.get() || self.in_pass() || self.servicing.replace(true) {
            return;
        }
        struct Done<'a>(&'a Cell<bool>);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _done = Done(&self.servicing);
        for _ in 0..DEFERRED_ROUNDS {
            if !self.alive.get() {
                return;
            }
            let Some(command) = self.controller.take_pending_command() else {
                return;
            };
            self.service_command(command, failure);
        }
        if self.controller.has_pending_command() {
            tracing::warn!(
                rounds = DEFERRED_ROUNDS,
                "scroll requests kept requesting scrolls; the latest waits for the next \
                 notification"
            );
        }
    }

    /// Close the owner for `successor`, the owner of the same scrollable's
    /// new configuration. On the same position, everything the owner
    /// accepted goes on as the successor's, under the sequences it began
    /// (each keeps the chain it snapshotted): a contact still down, the run
    /// in progress and the motion it drives, a held key, a drop autoscroll.
    /// A rebuild in the middle of a drag keeps the drag, and one in the
    /// middle of a fling keeps the fling and its bounce. Moving them runs no
    /// participant.
    pub(crate) fn retire_into(&self, successor: &ScrollOwner) {
        if self
            .controller
            .position()
            .ptr_eq(&successor.controller.position())
        {
            let contact = self.contact.borrow_mut().take();
            let driving = self.driving.borrow_mut().take();
            let keyboard = self.keyboard.borrow_mut().take();
            let autoscroll = self.autoscroll.borrow_mut().take();
            let sequences = contact
                .iter()
                .chain(driving.iter().map(|driving| &driving.sequence))
                .chain(keyboard.iter().map(|held| &held.sequence))
                .chain(autoscroll.iter().map(|(_, sequence)| sequence));
            for sequence in sequences {
                sequence.rebase_leaf(self, &successor.this);
            }
            // A sequence of a scrollable inside this one reaches the
            // successor through this node: the remainders it takes and the
            // settle it is owed follow the position.
            self.node.hand_to(&successor.node);
            if let Some(run) = driving.as_ref().and_then(|driving| driving.run.as_ref()) {
                *run.owner.borrow_mut() = successor.this.clone();
            }
            *successor.contact.borrow_mut() = contact;
            *successor.driving.borrow_mut() = driving;
            *successor.keyboard.borrow_mut() = keyboard;
            *successor.autoscroll.borrow_mut() = autoscroll;
            successor
                .notified_position
                .set(self.notified_position.take());
            // The hold is the position's, which the successor goes on with.
            self.close(Holding::GoesOn);
            return;
        }
        self.retire();
    }

    /// Close the owner: no new run, remainder or residual reaches it, and
    /// the sequences it holds end [`Cancelled`](ScrollEndReason::Cancelled).
    pub(crate) fn retire(&self) {
        self.close(Holding::Ends);
    }

    fn close(&self, holding: Holding) {
        if !self.alive.replace(false) {
            return;
        }
        let mut failure = FirstPanic::new();
        // Every slot is emptied before a settle tells a participant: no
        // borrow is held while user code runs.
        let contact = self.contact.borrow_mut().take();
        let driving = self.driving.borrow_mut().take();
        let autoscroll = self.autoscroll.borrow_mut().take();
        let keyboard = self.keyboard.borrow_mut().take();
        if let Some((_, sequence)) = autoscroll {
            sequence.finish_input();
            sequence.set_end_reason(ScrollEndReason::Cancelled);
            Self::settle(&sequence, ScrollEndReason::Cancelled, &mut failure);
        }
        if let Some(held) = keyboard {
            held.sequence.finish_input();
            held.sequence.set_end_reason(ScrollEndReason::Cancelled);
            Self::settle(&held.sequence, ScrollEndReason::Cancelled, &mut failure);
        }
        if let Some(contact) = contact {
            contact.cancel_contact();
            Self::settle(&contact, ScrollEndReason::Cancelled, &mut failure);
        }
        if let Some(driving) = driving {
            if driving.run.is_some() {
                failure.contain(|| self.controller.writer().withdraw_path());
                driving.sequence.run_finished();
            }
            if !driving.sequence.has_runs() {
                driving
                    .sequence
                    .end(ScrollEndReason::Cancelled, &mut failure);
            }
        }
        if holding == Holding::Ends {
            let _: Option<()> = failure.contain(|| self.controller.writer().release_hold());
        }
        failure.resume();
    }

    // -- Geometry -----------------------------------------------------------

    /// This owner's axis as a channel axis index (`0` is `x`).
    fn axis_index(&self) -> usize {
        match self.axis {
            Axis::Horizontal => 0,
            Axis::Vertical => 1,
        }
    }

    /// The part of a physical vector along this owner's offset.
    fn to_scroll(&self, physical: Vec2) -> f64 {
        let along = match self.axis {
            Axis::Vertical => physical.y,
            Axis::Horizontal => physical.x,
        };
        if self.reversed { -along } else { along }
    }

    /// A change of this owner's offset as a physical vector.
    fn to_physical(&self, scroll: f64) -> Vec2 {
        let along = if self.reversed { -scroll } else { scroll };
        match self.axis {
            Axis::Vertical => Vec2::new(0.0, along),
            Axis::Horizontal => Vec2::new(along, 0.0),
        }
    }

    /// The physical delta of a finger moving `finger` along this owner's
    /// axis: the content follows the finger, so the offset moves against it.
    pub(crate) fn finger_to_physical(&self, finger: f64) -> Vec2 {
        match self.axis {
            Axis::Vertical => Vec2::new(0.0, -finger),
            Axis::Horizontal => Vec2::new(-finger, 0.0),
        }
    }

    // -- Sequences ----------------------------------------------------------

    fn remainder_rule(&self, device: ScrollDevice) -> RemainderHandoff {
        match device {
            ScrollDevice::Pointer { kind, .. } => self
                .env
                .settings
                .borrow()
                .snapshot_for(kind)
                .remainder_handoff(),
            _ => RemainderHandoff::NextSequence,
        }
    }

    /// A fresh sequence id from the binding's issuer, for input no binding
    /// dispatch named.
    fn mint(&self) -> Option<InputSequenceId> {
        self.env.sequences.mint()
    }

    /// The sequence the binding is dispatching input of.
    pub(crate) fn dispatched_sequence(&self) -> Option<InputSequenceId> {
        self.env.sequences.dispatched()
    }

    /// The sequence the binding is dispatching input of, or a fresh one.
    fn dispatched_or_mint(&self) -> Option<InputSequenceId> {
        self.env.sequences.dispatched_or_mint()
    }

    /// Replace the driving sequence. The outgoing one ends unless it is the
    /// incoming one, still runs elsewhere, or is a contact still down;
    /// a run cut short ends it [`Preempted`](ScrollEndReason::Preempted).
    fn drive(&self, incoming: Option<Driving>, failure: &mut FirstPanic) {
        let incoming_sequence = incoming
            .as_ref()
            .map(|driving| Rc::as_ptr(&driving.sequence));
        let outgoing = self.driving.replace(incoming);
        let Some(outgoing) = outgoing else {
            return;
        };
        if outgoing.run.is_some() {
            failure.contain(|| self.controller.writer().withdraw_path());
            outgoing.sequence.run_finished();
        }
        let sequence = &outgoing.sequence;
        if incoming_sequence == Some(Rc::as_ptr(sequence))
            || sequence.is_ended()
            || sequence.has_runs()
            || (sequence.is_contact() && sequence.is_live())
        {
            return;
        }
        let reason = if outgoing.run.is_some() {
            ScrollEndReason::Preempted
        } else {
            sequence.end_reason()
        };
        sequence.end(reason, failure);
    }

    /// New user input `incoming` reached this leaf: the fling it handed to a
    /// scrollable above, still running under the sequence the leaf drove,
    /// stops, and that sequence ends [`Preempted`](ScrollEndReason::Preempted)
    /// before the new one starts (ADR-0209 §4). The leaf may take the input
    /// whole, so no remainder would reach the ancestor to catch it.
    fn preempt_handoff(&self, incoming: Option<InputSequenceId>, failure: &mut FirstPanic) {
        let handed_off = self
            .driving
            .borrow()
            .as_ref()
            .filter(|driving| {
                driving.run.is_none()
                    && Some(driving.sequence.id()) != incoming
                    && driving.sequence.has_runs()
                    && !driving.sequence.is_ended()
            })
            .map(|driving| Rc::clone(&driving.sequence));
        if let Some(sequence) = handed_off {
            sequence.preempt_runs(failure);
        }
    }

    /// Stop the run this owner drives if it belongs to `sequence`.
    pub(crate) fn stop_run_of(&self, sequence: &ScrollSequence, failure: &mut FirstPanic) {
        let drives = self.driving.borrow().as_ref().is_some_and(|driving| {
            driving.run.is_some() && std::ptr::eq(Rc::as_ptr(&driving.sequence), sequence)
        });
        if drives {
            self.stop_motion(failure);
        }
    }

    /// End `sequence` once nothing drives it any more: no run, and no live
    /// input — a contact still down, a wheel burst that may go on.
    fn settle(sequence: &ScrollSequence, reason: ScrollEndReason, failure: &mut FirstPanic) {
        if !sequence.has_runs() && !sequence.is_live() {
            sequence.end(reason, failure);
        }
    }

    /// Start (or continue) the contact sequence `id`: a press or a drag on
    /// this scrollable. It preempts whatever motion the owner drives.
    fn begin_contact_with(
        self: &Rc<Self>,
        id: Option<InputSequenceId>,
        device: ScrollDevice,
        failure: &mut FirstPanic,
    ) -> Option<Rc<ScrollSequence>> {
        let current = self.contact.borrow().clone();
        if let Some(current) = &current
            && Some(current.id()) == id
            && current.is_live()
        {
            return Some(Rc::clone(current));
        }
        let id = id.or_else(|| self.mint())?;
        let _ = self.catch_up(failure);
        self.preempt_handoff(Some(id), failure);
        let sequence = ScrollSequence::new(self, id, device, true, self.remainder_rule(device));
        self.contact_origin
            .set(Some((id, self.controller.pixels())));
        let outgoing = self.contact.replace(Some(Rc::clone(&sequence)));
        let was_running = self
            .driving
            .borrow()
            .as_ref()
            .is_some_and(|driving| driving.run.is_some());
        self.drive(None, failure);
        if was_running {
            self.stop_fling(failure);
        }
        if let Some(outgoing) = outgoing {
            outgoing.cancel_contact();
            Self::settle(&outgoing, ScrollEndReason::Cancelled, failure);
        }
        sequence.start(failure);
        Some(sequence)
    }

    /// A drag of this scrollable started: the contact's sequence, the one a
    /// press on the moving scrollable already began or a new one that
    /// preempts whatever motion the scrollable drives.
    pub(crate) fn begin_contact(
        self: &Rc<Self>,
        id: Option<InputSequenceId>,
        kind: PointerKind,
        device: Option<DeviceId>,
    ) {
        let mut failure = FirstPanic::new();
        let _ = self.begin_contact_with(id, ScrollDevice::Pointer { kind, device }, &mut failure);
        failure.resume();
    }

    /// The live contact sequence.
    pub(crate) fn contact(&self) -> Option<Rc<ScrollSequence>> {
        self.contact
            .borrow()
            .clone()
            .filter(|sequence| sequence.is_live())
    }

    /// Start (or continue) the contactless sequence `id` on this leaf: a
    /// wheel latch, an assistive action, a programmatic scroll.
    fn begin_contactless(
        self: &Rc<Self>,
        id: InputSequenceId,
        device: ScrollDevice,
        failure: &mut FirstPanic,
    ) -> Rc<ScrollSequence> {
        // An id is one sequence: input still naming one that already ended
        // (its latch lapsed) is no new sequence, and moves the leaf alone.
        if let Some(driving) = self.driving.borrow().as_ref()
            && driving.sequence.id() == id
            && driving.position == 0
        {
            return Rc::clone(&driving.sequence);
        }
        let sequence = ScrollSequence::new(self, id, device, false, self.remainder_rule(device));
        self.drive(
            Some(Driving {
                sequence: Rc::clone(&sequence),
                position: 0,
                run: None,
            }),
            failure,
        );
        sequence.start(failure);
        sequence
    }

    /// Whether live input drives this owner: a contact still down, a held
    /// key, a drop autoscroll. A programmatic scroll never ends it.
    fn driven_by_input(&self) -> bool {
        self.contact().is_some()
            || self
                .keyboard
                .borrow()
                .as_ref()
                .is_some_and(|held| !held.sequence.is_ended())
            || self
                .autoscroll
                .borrow()
                .as_ref()
                .is_some_and(|(_, sequence)| !sequence.is_ended())
    }

    /// A programmatic sequence: it replaces the motion the owner drives,
    /// but never live input (a contact still down, a held key, a drop
    /// autoscroll), which keeps its sequence.
    fn begin_programmatic(
        self: &Rc<Self>,
        id: InputSequenceId,
        failure: &mut FirstPanic,
    ) -> Rc<ScrollSequence> {
        let device = ScrollDevice::Programmatic;
        if self.driven_by_input() {
            let sequence =
                ScrollSequence::new(self, id, device, false, RemainderHandoff::NextSequence);
            sequence.start(failure);
            return sequence;
        }
        self.begin_contactless(id, device, failure)
    }

    // -- Steps --------------------------------------------------------------

    /// Dispatch a user delta of the live contact pointing at `focal` (this
    /// leaf's plane): `physical` through the chain, the leaf taking what its
    /// physics admits.
    pub(crate) fn drag(&self, physical: Vec2, focal: Point) {
        let Some(sequence) = self.contact() else {
            return;
        };
        if !self.alive.get() || self.refused() {
            return;
        }
        let mut failure = FirstPanic::new();
        let position = self.controller.position();
        sequence.aim(focal);
        sequence.dispatch(
            0,
            ScrollCause::UserInput,
            physical,
            |offer, failure| {
                let delta = self.to_scroll(offer);
                if delta == 0.0 {
                    return Vec2::ZERO;
                }
                // The user's direction, for activity subscribers (a floating
                // header's snap decision).
                self.env.activity.steer(&self.controller, delta, failure);
                let pixels = self.controller.pixels();
                let metrics = ScrollMetrics::from(&position);
                let target = self
                    .physics()
                    .apply_boundary_conditions(&metrics, pixels + delta);
                if !target.is_finite() {
                    return Vec2::ZERO;
                }
                self.publish(target, ScrollCause::UserInput);
                self.to_physical(target - pixels)
            },
            &mut failure,
        );
        failure.resume();
    }

    /// The user's contact began a drag of this scrollable: scrolling. Call
    /// after the grab stopped the run, whose settled status ends the
    /// activity of the motion the grab caught.
    pub(crate) fn begin_drag_activity(&self) {
        let mut failure = FirstPanic::new();
        self.env.activity.raise(&self.controller, &mut failure);
        failure.resume();
    }

    /// A wheel or trackpad packet moves this scrollable by `delta` offset
    /// units, now or through the easing it starts: scrolling, in the
    /// packet's direction.
    pub(crate) fn wheel_activity(&self, delta: f64) {
        let mut failure = FirstPanic::new();
        self.env
            .activity
            .step(&self.controller, delta, &mut failure);
        failure.resume();
    }

    /// Dispatch a contactless step that moves this leaf to `target` and
    /// report what moved: a precise wheel packet, an assistive action or a
    /// jump.
    fn step_to(
        &self,
        sequence: &ScrollSequence,
        cause: ScrollCause,
        target: f64,
        failure: &mut FirstPanic,
    ) {
        if !self.alive.get() || (cause != ScrollCause::Programmatic && self.refused()) {
            return;
        }
        let pixels = self.controller.pixels();
        let available = self.to_physical(target - pixels);
        if !(available.x.is_finite() && available.y.is_finite()) {
            // Finite ends whose distance overflows (a jump across extents
            // near `f64::MAX`): no step can carry it, so the leaf lands the
            // target itself rather than the channel dropping the move.
            self.publish(target, cause);
            return;
        }
        sequence.dispatch(
            0,
            cause,
            available,
            |offer, _| {
                let now = self.controller.pixels();
                let next = if offer == available && now == pixels {
                    target
                } else {
                    now + self.to_scroll(offer)
                };
                if !next.is_finite() {
                    return Vec2::ZERO;
                }
                self.publish(next, cause);
                self.to_physical(next - now)
            },
            failure,
        );
    }

    /// A precise or unknown wheel packet moving this leaf to `target`, under
    /// the binding's latch for its source.
    pub(crate) fn wheel_step(&self, sequence: &ScrollSequence, cause: ScrollCause, target: f64) {
        let mut failure = FirstPanic::new();
        self.step_to(sequence, cause, target, &mut failure);
        failure.resume();
    }

    /// A wheel packet of `delta` (scroll coordinates) that cannot move this
    /// leaf, at its extent: when a participant connection sits between the
    /// leaf and the nearest enclosing scrollable, the packet still runs
    /// through the chain under the binding's latch for its source, the leaf
    /// taking nothing, so that connection gets its turn by the chain's own
    /// latch (ADR-0209 §5). Returns whether the chain took part of it: the
    /// leaf then claims the packet. Without such a connection nothing is
    /// dispatched, and the enclosing scrollable's own claim decides.
    pub(crate) fn wheel_at_extent(
        self: &Rc<Self>,
        device: ScrollDevice,
        cause: ScrollCause,
        delta: f64,
        focal: Point,
    ) -> bool {
        if !self.alive.get()
            || self.refused()
            || !self
                .node
                .parent()
                .is_some_and(|parent| parent.is_user_connection())
        {
            return false;
        }
        let Some(sequence) = self.wheel_sequence(device) else {
            return false;
        };
        sequence.aim(focal);
        let mut failure = FirstPanic::new();
        let consumed = sequence.dispatch(
            0,
            cause,
            self.to_physical(delta),
            |_, _| Vec2::ZERO,
            &mut failure,
        );
        failure.resume();
        consumed != Vec2::ZERO
    }

    /// A delta of the current run: the controller ticked.
    pub(crate) fn tick(self: &Rc<Self>) {
        let mut failure = FirstPanic::new();
        // A delta of a run built for extents the content no longer has
        // would carry the offset past them: the rebuilt run moves it instead.
        let rebuilt = self.follow_extents(&mut failure);
        failure.resume();
        if rebuilt {
            return;
        }
        let value = self.fling.value();
        let (sequence, position, run) = {
            let driving = self.driving.borrow();
            match driving.as_ref() {
                Some(Driving {
                    sequence,
                    position,
                    run: Some(run),
                }) => (Rc::clone(sequence), *position, Rc::clone(run)),
                // A value the owner did not start (a reset to the shown
                // pixels before a run) is not a scroll.
                _ => return,
            }
        };
        if !value.is_finite() {
            return;
        }
        let last = run.last.replace(value);
        let shown = self.controller.position();
        let [value, last] =
            [value, last].map(|value| shown.offset_from_viewport(value, run.viewport));
        // Where the run takes the leaf from the offset shown: along its way to a target, or by its own
        // step, to its value less what participants took.
        let pixels = self.controller.pixels();
        let ends_at =
            |scroll_run: &ScrollRun| shown.offset_from_viewport(scroll_run.last, run.viewport);
        let (course, delta) = match &run.course {
            // The value of a curve that arrives early stands at its end while layout goes on.
            Course::To(scroll_run) if value == last && !is_in_step(value, ends_at(scroll_run)) => {
                (None, 0.0)
            }
            Course::To(scroll_run) => {
                let course = self
                    .way_laid_out(scroll_run)
                    .step(last, value, ends_at(scroll_run));
                (Some(course), course - pixels)
            }
            Course::Release(release) => {
                let taken = release.deflected.get();
                let course = is_in_step(pixels, last - taken).then_some(value - taken);
                (course, value - last)
            }
        };
        let mut failure = FirstPanic::new();
        if delta == 0.0 {
            // The first frame of a run shows no step of it yet; a frame that is late right after it
            // shows the way ahead all the same.
            // What encloses it may take the first step, which only that step tells.
            let path = (sequence.is_alone())
                .then(|| self.path_from(&run, pixels, value, &mut failure))
                .flatten();
            if path.is_some() {
                failure.contain(|| {
                    self.writer()
                        .set_pixels_along(pixels, path, run.cause.offset_write());
                });
            }
            failure.resume();
            return;
        }
        let leaf_offer = Cell::new(Vec2::ZERO);
        let available = self.to_physical(delta);
        let consumed = sequence.dispatch(
            position,
            run.cause,
            available,
            |offer, failure| {
                // The run is authoritative over its own leaf: a bouncing run
                // overscrolls on purpose. Its course, less what participants
                // take now, is written exactly, so a run that ends at an
                // extent rests on it. A release whose leaf layout moved
                // elsewhere takes the step from there.
                leaf_offer.set(offer);
                let next = course.map_or_else(
                    || self.controller.pixels() + self.to_scroll(offer),
                    |course| course - self.to_scroll(available - offer),
                );
                let path = (offer == available)
                    .then(|| self.path_from(&run, next, value, failure))
                    .flatten();
                self.publish_along(next, path, run.cause);
                offer
            },
            &mut failure,
        );
        // What the run moved that the leaf did not: participants took it.
        let lag = self.to_scroll(consumed - leaf_offer.get());
        if lag.is_finite() {
            match &run.course {
                Course::To(scroll_run) => {
                    let (way, viewport) = scroll_run.way.get();
                    let way = way.stepped(self.controller.pixels(), lag);
                    scroll_run.way.set((way, viewport));
                }
                Course::Release(release) => release.deflected.set(release.deflected.get() + lag),
            }
        }
        failure.resume();
    }

    /// Whether the application sleeps while the window shows the run (ADR-0641): not where somebody
    /// hears each step of it, and not in the easing of a wheel, in which a click is for the row under
    /// it, which the tree finds where it laid the row out.
    fn sleeps_through(&self, run: &RunTag) -> bool {
        let position = self.controller.position();
        let is_heard = position.is_heard_at_each_step() || self.env.motion.borrow().is_some();
        run.cause != ScrollCause::UserInput && !is_heard
    }

    /// When the run wants its next tick; `None` for the next frame.
    fn next_tick_at(&self) -> Option<Duration> {
        let sleeps = self.sleeps_through((self.driving.borrow().as_ref()?.run.as_ref())?);
        (sleeps.then(|| next_frame_at(&self.controller.position()))).flatten()
    }

    /// The path the run goes on along from `next`, a step that takes the leaf where the run's value
    /// `value` says: `None` where the leaf goes another way than the run from here on, so that only a
    /// tick tells where.
    fn path_from(
        &self,
        run: &RunTag,
        next: f64,
        value: f64,
        failure: &mut FirstPanic,
    ) -> Option<PathTrack> {
        let shown = self.controller.position();
        if !shown.takes_paths()
            || run.viewport.to_bits() != shown.viewport_dimension().to_bits()
            || self.node.is_under_user_connection()
        {
            return None;
        }
        if let Course::To(scroll_run) = &run.course {
            let beside = self.way_laid_out(scroll_run).end() - scroll_run.last;
            if !is_in_step(next - value, beside) {
                return None;
            }
        }
        // A curve that panics ahead of this step does not cost the step.
        (failure.contain(|| path_of(&self.fling, self.sleeps_through(run)))).flatten()
    }

    /// Takes the leaf to where the screen shows it, when its run is late for its frame: what reads the
    /// offset or moves it from there starts from what the user sees. The run goes on from there too.
    /// Answers how fast it goes there, in offset units a second; `None` when nothing was late.
    pub(crate) fn catch_up(&self, failure: &mut FirstPanic) -> Option<f64> {
        let run = self.driving.borrow().as_ref()?.run.clone()?;
        let position = self.controller.position();
        let pixels = self.controller.pixels();
        // A pager resized since keeps its page by another offset than the one shown.
        if !self.alive.get() || position.offset_from_viewport(pixels, run.viewport) != pixels {
            return None;
        }
        let (offset, velocity) = shown_late(&position, &self.fling)?;
        // The next frame shows this step; a run that starts from it goes on in the frame after.
        self.moved_after.set(self.fling.frame());
        run.last.set(run.last.get() + offset - pixels);
        if let Course::To(scroll_run) = &run.course {
            let (way, viewport) = scroll_run.way.get();
            scroll_run.way.set((way.stepped(offset, 0.0), viewport));
        }
        failure.contain(|| self.publish(offset, run.cause));
        Some(velocity)
    }

    /// Where the screen shows the leaf: the offset, or where the window took the content to since,
    /// when the run is late for its frame.
    pub(crate) fn offset_on_screen(&self) -> f64 {
        shown_late(&self.controller.position(), &self.fling)
            .map_or_else(|| self.controller.pixels(), |(offset, _)| offset)
    }

    /// A descendant's remainder reached this scrollable: take what fits
    /// within the extents (ADR-0209 §6a). Programmatic steps are the
    /// descendant's own. While this owner runs motion of its own (a settle
    /// spring, a fling, a snap), a user's remainder it can take catches it:
    /// the run stops, its sequence ends `Preempted`, and the owner moves by
    /// what it takes alone. A remainder it cannot take leaves the run going,
    /// and framework motion from below (`SideEffect`) takes nothing from it.
    pub(crate) fn take_remainder(&self, step: &ScrollStep, failure: &mut FirstPanic) -> Vec2 {
        if !self.alive.get() || step.cause == ScrollCause::Programmatic {
            return Vec2::ZERO;
        }
        let _ = self.catch_up(failure);
        if self.runs_motion() {
            let catches = matches!(step.cause, ScrollCause::UserInput | ScrollCause::Momentum);
            if !catches || self.within_extents(step.available).is_none() {
                return Vec2::ZERO;
            }
            self.stop_motion(failure);
        }
        let taken = self.take_within_extents(step.available, step.cause);
        let delta = self.to_scroll(taken);
        if delta != 0.0 {
            // A remainder is a scroll reaching this view, so its activity
            // subscribers (a floating header's reveal and snap) hear it as
            // they hear a scroll of this view. The user's input and the
            // platform's momentum move it in the user's direction, which is
            // recorded; motion the framework drives on the user's behalf (a
            // drop autoscroll's step) is no direction of the user, and
            // reports the one recorded. The sequence settles this owner when
            // it ends (`settle_owed`), which ends the activity unless a run
            // follows. A subscriber that panics leaves the step taken and its
            // panic with the chain's.
            if step.cause == ScrollCause::SideEffect {
                self.env.activity.raise(&self.controller, failure);
                self.env.activity.report(&self.controller, failure);
            } else {
                self.env.activity.step(&self.controller, delta, failure);
            }
        }
        taken
    }

    /// A release ended where no run carries the scroll on (none started, or
    /// code that took the owner over moved it without one): the activity
    /// the drag, hold or remainder began ends here. A run ends it when it
    /// comes to rest. Called before the caller resumes `failure`, so a
    /// panic held from the release still ends the activity.
    fn end_activity_at_rest(&self, failure: &mut FirstPanic) {
        if !self.runs_motion() {
            self.env.activity.end(&self.controller, failure);
            let _: Option<()> = failure.contain(|| self.controller.writer().release_hold());
        }
    }

    /// A key, a wheel pulse or a move stepped the offset and started no run
    /// of its own: its activity ends after the frame that lays the offset
    /// out, if the scroll still rests then. A drag under way, now or begun
    /// before that frame, and a run, of code that took the owner over or
    /// started before that frame, carry the scroll on: their end ends it.
    /// That frame asks the owner that serves the position then, which is
    /// this one's successor when a rebuild replaced it. Called before the
    /// caller resumes `failure`, so a listener that panicked on the step
    /// still sees the scroll end.
    fn end_pulse_at_rest(&self, failure: &mut FirstPanic) {
        if !self.rests() {
            return;
        }
        let post_frame = self.env.post_frame.borrow().clone();
        let env = Rc::downgrade(&self.env);
        let position = self.controller.position();
        self.env.activity.end_after_frame(
            &self.controller,
            post_frame.as_ref(),
            move || {
                env.upgrade()
                    .is_some_and(|env| env.serving_rests(&position))
            },
            failure,
        );
    }

    /// Whether nothing carries a scroll of this owner on: no contact is
    /// down, the owner drives no run and its fling controller runs none
    /// (a programmatic animation is the controller's own).
    pub(crate) fn rests(&self) -> bool {
        self.contact().is_none() && !self.runs_motion() && !self.fling.is_animating()
    }

    /// A wheel or trackpad packet stepped the offset with no easing: its
    /// pulse ends as a key's does.
    pub(crate) fn end_wheel_pulse(self: &Rc<Self>) {
        let mut failure = FirstPanic::new();
        self.end_pulse_at_rest(&mut failure);
        failure.resume();
    }

    /// Whether the owner drives a run of its own now.
    fn runs_motion(&self) -> bool {
        self.driving
            .borrow()
            .as_ref()
            .is_some_and(|driving| driving.run.is_some())
    }

    /// Whether a press catches the motion the owner drives (ADR-0208 rule
    /// 4): a release's fling, snap or settle, or a programmatic animation (a
    /// pager turning to a page). A notched wheel's easing, the one run whose
    /// steps are the user's own input, is no motion a press stops: a click
    /// during it reaches the content, as it does in a browser.
    pub(crate) fn catchable(&self) -> bool {
        self.driving.borrow().as_ref().is_some_and(|driving| {
            driving
                .run
                .as_ref()
                .is_some_and(|run| run.cause != ScrollCause::UserInput)
        })
    }

    /// The scroll position notified, perhaps with the extents a layout
    /// committed: a release run built for others is rebuilt, and any run in a
    /// viewport squeezed to no length ended, before the next frame ticks it
    /// ([`follow_extents`](Self::follow_extents)).
    pub(crate) fn follow_content_extents(self: &Rc<Self>) {
        let mut failure = FirstPanic::new();
        let is_followed = self.follow_extents(&mut failure);
        let position = self.controller.position();
        // A pager squeezed to nothing has no place: seen again, it is where it stood before.
        if position.cached_page().is_none() {
            let now = ScrollMetrics::from(&position);
            let snap = self.snap();
            let notified_position = NotifiedPosition { metrics: now, snap };
            let before = self.notified_position.replace(Some(notified_position));
            if let Some(before) = &before
                && !is_followed
            {
                self.settle_at_new_extents(before, &now, &mut failure);
            }
            // The last of a policy is user code to drop.
            failure.retire(before);
        }
        failure.resume();
    }

    /// A leaf that rested on a target of its snap policy goes on resting on one: extents that moved
    /// an end it stood at can leave it between two, and it settles as a release from rest would. One
    /// that was elsewhere, as a jump puts it, stays where it is.
    fn settle_at_new_extents(
        self: &Rc<Self>,
        before: &NotifiedPosition,
        now: &ScrollMetrics,
        failure: &mut FirstPanic,
    ) {
        let ends = |metrics: &ScrollMetrics| {
            [metrics.min_scroll_extent, metrics.max_scroll_extent].map(f64::to_bits)
        };
        let is_free =
            || self.alive.get() && !self.in_pass() && self.rests() && !self.awaits_settle();
        if ends(&before.metrics) == ends(now) || !is_free() {
            return;
        }
        let (Some(old), Some(new)) = (&before.snap, self.snap()) else {
            return;
        };
        let is_on_target = |snap: &SharedSnapPolicy, metrics: &ScrollMetrics| {
            let target = snap_target(&**snap, metrics, 0.0, metrics.pixels);
            (target - metrics.pixels).abs() < AT_TARGET
        };
        // The policy is user code, which may move the leaf or replace its owner.
        let leaves_it =
            failure.contain(|| is_on_target(old, &before.metrics) && !is_on_target(&new, now));
        failure.retire(new);
        let stands = self.controller.pixels().to_bits() == now.pixels.to_bits();
        if leaves_it == Some(true) && stands && is_free() {
            self.settle_from_rest(failure);
        }
    }

    /// Settles this leaf as a release from rest would, as a scroll of its own.
    fn settle_from_rest(self: &Rc<Self>, failure: &mut FirstPanic) {
        let Some(id) = self.mint() else {
            return;
        };
        let sequence = self.begin_programmatic(id, failure);
        sequence.finish_input();
        let ratio = self.device_pixel_ratio();
        if self.start_run(&sequence, 0, 0.0, ratio, failure) != RunStart::Running {
            Self::settle(&sequence, ScrollEndReason::Released, failure);
        }
        self.end_activity_at_rest(failure);
    }

    /// Rebuild the release run the owner drives when the content extents
    /// changed under it, from the shown offset at the run's current
    /// velocity, under the same sequence and in the mode the release
    /// started in: a fling that a shrinking list's new end cuts short stops
    /// on it (or bounces back to it), one in a list that grew coasts on, and
    /// a snap settles on its target, clamped to the new extents. A run of a viewport squeezed to no
    /// length ends on the page it was going to. Returns
    /// whether the run was replaced or ended.
    fn follow_extents(self: &Rc<Self>, failure: &mut FirstPanic) -> bool {
        if !self.alive.get() || self.in_pass() || self.rebuilding.get() {
            return false;
        }
        let Some((sequence, position, run)) = self.driving.borrow().as_ref().and_then(|driving| {
            let run = driving.run.as_ref()?;
            Some((
                Rc::clone(&driving.sequence),
                driving.position,
                Rc::clone(run),
            ))
        }) else {
            return false;
        };
        let shown = self.controller.position();
        if shown.cached_page().is_some() {
            // A viewport of no length shows no motion: the pager is on the page the run was
            // going to when it is seen again, and a page asked for meanwhile is not run over.
            let is_moved = run
                .aim()
                .is_some_and(|(target, viewport)| shown.rest_at_while_collapsed(target, viewport));
            self.end_run(&sequence, &run, failure);
            if is_moved {
                // Who heard of the collapse before this owner did read the page the run was over.
                failure.contain(|| self.writer().notify());
            }
            return true;
        }
        let release = match &run.course {
            Course::Release(release) => release,
            Course::To(scroll_run) => {
                self.way_laid_out(scroll_run);
                return false;
            }
        };
        let extents = (
            self.controller.min_scroll_extent(),
            self.controller.max_scroll_extent(),
        );
        let (min, max) = release.extents;
        if min.to_bits() == extents.0.to_bits() && max.to_bits() == extents.1.to_bits() {
            return false;
        }
        // A settle on a target that both extents hold goes on as it is: a rebuilt one would go the same
        // way, and ask the physics and tell the activity anew. Not where layout clamped the offset
        // under it, or a participant took of its steps: its
        // remaining motion would land the leaf off the target.
        let is_held = self.reaches_its_aim(&run);
        let last = shown.offset_from_viewport(run.last.get(), run.viewport);
        if is_held && !release.is_cut_short && is_in_step(self.controller.pixels(), last) {
            return false;
        }
        let (mode, device_pixel_ratio) = (release.mode.clone(), release.device_pixel_ratio);
        // The simulation and the physics are user code: one that panics ends
        // the run here, and its failure resumes when the entry point's work
        // is done.
        let mut started = RunStart::Rest;
        struct Rebuilt<'a>(&'a Cell<bool>);
        impl Drop for Rebuilt<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        failure.contain(|| {
            self.rebuilding.set(true);
            let _rebuilt = Rebuilt(&self.rebuilding);
            let mut rebuild = FirstPanic::new();
            let late = self.catch_up(&mut rebuild);
            if !self.drives(&run) {
                // A listener of that offset took the owner over.
                started = RunStart::TakenOver;
                rebuild.resume();
                return;
            }
            // A path that came to an end of the content as it was says nothing of a run without it.
            let pixels = self.controller.pixels();
            let late = late.filter(|_| min < pixels && pixels < max);
            // Offset units of the viewport the run was built in, a second.
            let velocity = late
                .unwrap_or_else(|| shown.offset_from_viewport(self.fling.velocity(), run.viewport));
            started = self.start_release(
                &sequence,
                position,
                velocity,
                device_pixel_ratio,
                ReleaseStart::Rebuild(mode),
                &mut rebuild,
            );
            rebuild.resume();
        });
        match started {
            RunStart::Running => {}
            // Nothing to run from here, or user code moved the offset while
            // the rebuild was starting: the obsolete run ends where it is
            // rather than apply its stale motion to the new offset. A run
            // that user code started in its place goes on.
            RunStart::Rest | RunStart::TakenOver => {
                self.end_run(&sequence, &run, failure);
            }
        }
        true
    }

    /// Whether the extents hold the offset `run` goes to.
    fn reaches_its_aim(&self, run: &RunTag) -> bool {
        let position = self.controller.position();
        run.aim().is_some_and(|(target, viewport)| {
            holds(
                (position.min_scroll_extent(), position.max_scroll_extent()),
                position.offset_from_viewport(target, viewport),
            )
        })
    }

    /// The course of a run from the offset shown, whose values end with `target`, to `asked`: the same
    /// offset, or one past the end the content has now.
    fn course_to(&self, target: f64, asked: f64) -> Course {
        let shown = self.controller.position();
        let extents = (shown.min_scroll_extent(), shown.max_scroll_extent());
        Course::To(ScrollRun {
            last: target,
            way: Cell::new((
                Way::new(
                    asked,
                    self.controller.pixels(),
                    extents,
                    shown.corrected_by_layout(),
                ),
                shown.viewport_dimension(),
            )),
        })
    }

    /// The way of a run from the offset shown, in the viewport and the content as layout left them
    /// ([`Way::laid_out`]).
    fn way_laid_out(&self, scroll_run: &ScrollRun) -> Way {
        let shown = self.controller.position();
        let (way, viewport) = scroll_run.way.get();
        let way = way
            .rescaled(|offset| shown.offset_from_viewport(offset, viewport))
            .laid_out(
                self.controller.pixels(),
                (shown.min_scroll_extent(), shown.max_scroll_extent()),
                shown.corrected_by_layout(),
            );
        scroll_run.way.set((way, shown.viewport_dimension()));
        way
    }

    /// End `run` of `sequence` where the leaf is, if the owner still drives it, and the sequence if nothing
    /// else does.
    fn end_run(&self, sequence: &Rc<ScrollSequence>, run: &Rc<RunTag>, failure: &mut FirstPanic) {
        if self.detach_run(run).is_some() {
            failure.contain(|| self.writer().withdraw_path());
            self.stop_fling(failure);
        }
        Self::settle(sequence, sequence.end_reason(), failure);
    }

    // -- Runs ---------------------------------------------------------------

    /// Make a run of `sequence` at `position` the one the controller's ticks
    /// belong to, from `start`. Call before starting or retargeting the
    /// controller, so the outgoing run's continuation sees it lost.
    fn attach_run(
        &self,
        sequence: &Rc<ScrollSequence>,
        position: usize,
        cause: ScrollCause,
        start: f64,
        course: Course,
        failure: &mut FirstPanic,
    ) -> Rc<RunTag> {
        let run = Rc::new(RunTag::new(
            self.this.clone(),
            cause,
            start,
            self.controller.position().viewport_dimension(),
            course,
        ));
        sequence.run_started();
        self.drive(
            Some(Driving {
                sequence: Rc::clone(sequence),
                position,
                run: Some(Rc::clone(&run)),
            }),
            failure,
        );
        run
    }

    /// Whether the owner lives and `run` is the one it drives.
    fn drives(&self, run: &Rc<RunTag>) -> bool {
        self.alive.get()
            && (self.driving.borrow().as_ref())
                .and_then(|driving| driving.run.as_ref())
                .is_some_and(|current| Rc::ptr_eq(current, run))
    }

    /// Detach `run` if it is still current, returning its sequence and
    /// position.
    fn detach_run(&self, run: &Rc<RunTag>) -> Option<(Rc<ScrollSequence>, usize)> {
        let mut driving = self.driving.borrow_mut();
        let current = driving.as_mut()?;
        if !current
            .run
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, run))
        {
            return None;
        }
        current.run = None;
        current.sequence.run_finished();
        Some((Rc::clone(&current.sequence), current.position))
    }

    /// The run a release at `velocity` in `mode` starts: the mode's
    /// physics' ballistic simulation, or a settle on the snap target clamped
    /// to the extents of `metrics`.
    fn release_simulation(
        mode: &ReleaseMode,
        position: &ScrollPosition,
        metrics: &ScrollMetrics,
        velocity: f64,
    ) -> Option<Box<dyn Simulation>> {
        match *mode {
            ReleaseMode::Physics(ref physics) => {
                physics.create_ballistic_simulation(metrics, velocity)
            }
            ReleaseMode::Snap {
                target,
                viewport,
                travel,
            } => {
                let aim = position.offset_from_viewport(target, viewport);
                let target = metrics
                    .ordered_extents()
                    .map_or(aim, |(min, max)| aim.clamp(min, max));
                // Cut short by the extents, the run is no longer the one the
                // policy planned: the spring brings it to their end.
                if travel == SnapTravel::Coast
                    && target == aim
                    && let Some(coast) = coast(metrics, target, velocity)
                {
                    return Some(Box::new(coast));
                }
                Some(Box::new(settle_spring(metrics, target, velocity)?))
            }
        }
    }

    /// Start the run a release at `velocity` (offset units per second)
    /// starts, as `sequence`'s motion at `position`.
    fn start_run(
        self: &Rc<Self>,
        sequence: &Rc<ScrollSequence>,
        position: usize,
        velocity: f64,
        device_pixel_ratio: DevicePixelRatio,
        failure: &mut FirstPanic,
    ) -> RunStart {
        self.start_release(
            sequence,
            position,
            velocity,
            device_pixel_ratio,
            ReleaseStart::Release,
            failure,
        )
    }

    /// Start the run `start` names at `velocity` (offset units per second),
    /// as `sequence`'s motion at `position`.
    fn start_release(
        self: &Rc<Self>,
        sequence: &Rc<ScrollSequence>,
        position: usize,
        velocity: f64,
        device_pixel_ratio: DevicePixelRatio,
        start: ReleaseStart,
        failure: &mut FirstPanic,
    ) -> RunStart {
        if !self.alive.get() {
            return RunStart::Rest;
        }
        let scroll_position = self.controller.position();
        let metrics =
            ScrollMetrics::from(&scroll_position).with_device_pixel_ratio(device_pixel_ratio);
        let generation = self.fling.run_generation();
        let is_current = || {
            self.alive.get()
                && self.fling.run_generation() == generation
                && self.controller.pixels() == metrics.pixels
        };
        // The snap policy, the physics, the simulation and the activity
        // listeners are user code: each runs contained, so a panic is held
        // in `failure` for the caller to resume once its sequence is
        // settled. A policy, physics or simulation that panics starts no
        // run; a listener that panics leaves the run going.
        let stopped = || {
            if is_current() {
                RunStart::Rest
            } else {
                RunStart::TakenOver
            }
        };
        let flung = match start {
            ReleaseStart::Release => velocity != 0.0,
            ReleaseStart::Rebuild(_) => false,
        };
        let mut planned = None;
        let chosen = match start {
            ReleaseStart::Rebuild(mode) => Some(mode),
            ReleaseStart::Release => failure.contain(|| match self.snap() {
                Some(snap) => {
                    let origin = self
                        .contact_origin
                        .get()
                        .filter(|&(id, _)| id == sequence.id())
                        .map_or(metrics.pixels, |(_, origin)| origin);
                    let aim = snap.target_from(&metrics, velocity, origin);
                    let target = within_range(&metrics, aim);
                    // The policy plans the way to the target it chose, not to
                    // the end that stands in for one out of range.
                    planned = (velocity != 0.0 && target == aim).then_some((snap, target));
                    ReleaseMode::Snap {
                        // Past the end the content has, the run stops there and goes on to it
                        // where the content grows.
                        target: if aim.is_finite() { aim } else { target },
                        viewport: metrics.viewport_dimension,
                        travel: SnapTravel::Spring,
                    }
                }
                None => ReleaseMode::Physics(self.physics()),
            }),
        };
        let Some(mut mode) = chosen else {
            return stopped();
        };
        // A policy that panics here still settles, on the spring.
        if let Some((snap, target)) = planned
            && let Some(way) = failure.contain(|| snap.travel(&metrics, velocity, target))
            && let ReleaseMode::Snap { travel, .. } = &mut mode
        {
            *travel = way;
        }
        // Determine transfer policy before owning a returned simulation. A
        // failing custom callback must not unwind through its arbitrary Drop.
        let residual = failure.contain(|| match &mode {
            ReleaseMode::Physics(physics) => physics.boundary_velocity(&metrics, velocity),
            ReleaseMode::Snap { .. } => None,
        });
        let Some(residual) = residual else {
            return stopped();
        };
        if !is_current() {
            return RunStart::TakenOver;
        }
        let simulation = failure
            .contain(|| Self::release_simulation(&mode, &scroll_position, &metrics, velocity));
        let Some(simulation) = simulation.flatten() else {
            return stopped();
        };
        // The physics, and the activity listeners below, may jump, replace
        // the owner or start another run: the simulation is then retired
        // contained, since its Drop is user code too.
        if !is_current() {
            failure.retire(simulation);
            return RunStart::TakenOver;
        }
        // A release with velocity of its own moves the way the user flung.
        // One at rest (a snap's or a bounce's settle, a lifted press, a key)
        // and a rebuilt run move the way their spring points, not the user:
        // they report the direction the user last scrolled in, which a
        // floating header's snap reads when the run ends.
        if flung {
            self.env.activity.fling(velocity);
        }
        self.env.activity.raise(&self.controller, failure);
        if !is_current() {
            failure.retire(simulation);
            return RunStart::TakenOver;
        }
        self.env.activity.report(&self.controller, failure);
        if !is_current() {
            failure.retire(simulation);
            return RunStart::TakenOver;
        }
        let is_cut_short = matches!(mode, ReleaseMode::Snap { target, viewport, .. }
        if !holds(
            (metrics.min_scroll_extent, metrics.max_scroll_extent),
            scroll_position.offset_from_viewport(target, viewport),
        ));
        let release = Release {
            extents: (metrics.min_scroll_extent, metrics.max_scroll_extent),
            is_cut_short,
            deflected: Cell::new(0.0),
            mode,
            device_pixel_ratio,
        };
        let run = self.attach_run(
            sequence,
            position,
            ScrollCause::SideEffect,
            metrics.pixels,
            Course::Release(release),
            failure,
        );
        // The next frame is to show one frame of the motion: a move the user made since the last
        // one is that, and the run goes on from it in the frame after.
        let is_moved = self
            .moved_after
            .get()
            .is_some_and(|frame| self.fling.frame() == Some(frame));
        // The controller samples the simulation as it starts it.
        let animated = failure.contain(|| {
            if is_moved {
                self.fling.animate_with(simulation)
            } else {
                self.fling.animate_with_at_once(simulation)
            }
        });
        let future = match animated {
            Some(Ok(future)) => future,
            Some(Err(_)) => {
                let _ = self.detach_run(&run);
                return RunStart::Rest;
            }
            None => {
                let _ = self.detach_run(&run);
                return stopped();
            }
        };
        let residual = residual.map(|velocity| Residual {
            velocity,
            edge: if velocity > 0.0 {
                metrics.max_scroll_extent
            } else {
                metrics.min_scroll_extent
            },
            device_pixel_ratio,
        });
        self.watch_run(&run, &future, residual);
        RunStart::Running
    }

    /// Settle what `run` started: hand a residual at the edge to the chain,
    /// or end the sequence once nothing else drives it. The owner that
    /// drives the run when it completes settles it.
    fn watch_run(&self, run: &Rc<RunTag>, future: &AnimationRunFuture, residual: Option<Residual>) {
        let run = Rc::clone(run);
        let generation = self.fling.run_generation();
        future.when_complete_or_cancel(move |result| {
            let owner = run.owner.borrow().upgrade();
            let Some(owner) = owner else {
                return;
            };
            let Some((sequence, position)) = owner.detach_run(&run) else {
                // A newer run or sequence took over, and accounted for this
                // one.
                return;
            };
            let mut failure = FirstPanic::new();
            failure.contain(|| owner.writer().withdraw_path());
            let rested = result.is_ok();
            if rested && owner.alive.get() && owner.fling.run_generation() == generation {
                // A same-pixel jump still queues an authoritative Cancel
                // even though no position notify services it. The run's
                // completion was published before those pixel listeners,
                // so honor their accepted command before old handoff work.
                if let Some(command) = owner.controller.take_pending_command() {
                    owner.service_command(command, &mut failure);
                    Self::settle(&sequence, sequence.end_reason(), &mut failure);
                    failure.resume();
                    return;
                }
                if let Some(residual) = residual
                    && run.reached(
                        owner.controller.pixels(),
                        residual.edge,
                        residual.device_pixel_ratio,
                    )
                    && sequence.hand_off(
                        position,
                        owner.to_physical(residual.velocity),
                        residual.device_pixel_ratio,
                        &mut failure,
                    ) == Handoff::Running
                {
                    failure.resume();
                    return;
                }
                // A participant took of the notch's steps: the leaf stands short of
                // its target.
                sequence.settle_leaf(&mut failure);
            }
            let reason = if rested {
                sequence.end_reason()
            } else {
                ScrollEndReason::Preempted
            };
            Self::settle(&sequence, reason, &mut failure);
            failure.resume();
        });
    }

    /// A residual from below: run it if this owner can move that way.
    pub(crate) fn accept_fling(
        self: &Rc<Self>,
        sequence: &Rc<ScrollSequence>,
        position: usize,
        physical: Vec2,
        device_pixel_ratio: DevicePixelRatio,
        failure: &mut FirstPanic,
    ) -> Acceptance {
        if !self.alive.get() {
            return Acceptance::Declined;
        }
        let velocity = self.to_scroll(physical);
        if velocity == 0.0 || !velocity.is_finite() {
            return Acceptance::Declined;
        }
        let metrics = ScrollMetrics::from(&self.controller.position())
            .with_device_pixel_ratio(device_pixel_ratio);
        let generation = self.fling.run_generation();
        // Ask the owner's real boundary policy whether motion in this
        // direction is admitted. Bouncing at an extent remains willing; a
        // hard clamp at the same extent declines.
        let proposed = metrics.pixels + velocity.signum();
        let allowed = self.physics().apply_boundary_conditions(&metrics, proposed);
        if !self.alive.get()
            || self.fling.run_generation() != generation
            || self.controller.pixels() != metrics.pixels
        {
            return Acceptance::Invalidated;
        }
        if !allowed.is_finite() || allowed == metrics.pixels {
            return Acceptance::Declined;
        }
        match self.start_run(sequence, position, velocity, device_pixel_ratio, failure) {
            RunStart::Running => Acceptance::Running,
            RunStart::Rest => Acceptance::Declined,
            // The residual is stale for everyone above.
            RunStart::TakenOver => Acceptance::Invalidated,
        }
    }

    /// Settle this owner after a sequence of the scrollables inside it moved
    /// it through a connection: a release at `physical` velocity, or rest.
    /// The run belongs to sequence `id` in this owner's own chain, so the
    /// participants above both hear the sequence once. Its own live contact
    /// keeps the offset. Returns whether a run started.
    pub(crate) fn settle_from_inside(
        self: &Rc<Self>,
        id: InputSequenceId,
        device: ScrollDevice,
        physical: Vec2,
        device_pixel_ratio: DevicePixelRatio,
    ) -> bool {
        let mut failure = FirstPanic::new();
        let started = self.settle_within(id, device, physical, device_pixel_ratio, &mut failure);
        failure.resume();
        started
    }

    /// The settle a sequence of a scrollable inside this one owes it for
    /// moving it (ADR-0209 §6a): [`settle_from_inside`](Self::settle_from_inside)
    /// at this owner's own device pixel ratio, within the failure custody of
    /// the pass that pays it.
    pub(crate) fn settle_owed(
        self: &Rc<Self>,
        id: InputSequenceId,
        device: ScrollDevice,
        physical: Vec2,
        failure: &mut FirstPanic,
    ) -> bool {
        self.settle_within(id, device, physical, self.device_pixel_ratio(), failure)
    }

    fn settle_within(
        self: &Rc<Self>,
        id: InputSequenceId,
        device: ScrollDevice,
        physical: Vec2,
        device_pixel_ratio: DevicePixelRatio,
        failure: &mut FirstPanic,
    ) -> bool {
        if !self.alive.get() || self.contact().is_some() {
            return false;
        }
        let sequence = self.begin_contactless(id, device, failure);
        sequence.finish_input();
        // A stop settles the controller, whose status ends the activity: an
        // idle one is left alone, so the activity the remainder began runs
        // on into the settle with the direction it recorded.
        if self.fling.is_animating() {
            self.stop_fling(failure);
        }
        let start = self.start_run(
            &sequence,
            0,
            self.to_scroll(physical),
            device_pixel_ratio,
            failure,
        );
        let started = start == RunStart::Running;
        if !started {
            Self::settle(&sequence, ScrollEndReason::Released, failure);
        }
        self.end_activity_at_rest(failure);
        started
    }

    // -- Wheel --------------------------------------------------------------

    /// The sequence a wheel or trackpad packet on this leaf belongs to: the
    /// binding's latch for its source.
    pub(crate) fn wheel_sequence(
        self: &Rc<Self>,
        device: ScrollDevice,
    ) -> Option<Rc<ScrollSequence>> {
        let id = self.dispatched_or_mint()?;
        let mut failure = FirstPanic::new();
        self.preempt_handoff(Some(id), &mut failure);
        let sequence = self.begin_contactless(id, device, &mut failure);
        failure.resume();
        Some(sequence)
    }

    /// A wheel or trackpad packet reached this leaf, moving it or not: the
    /// sequence it leads for the packet's latch ends where the binding says
    /// the latch ends, at its idle deadline or with this packet (ADR-0209
    /// §5), and the leaf comes to rest as `rest` says; `None` leaves it as the
    /// packet before it did. Call once the packet
    /// is handled, so a last packet's delta is still a step of the sequence.
    pub(crate) fn wheel_latch(&self, rest: Option<WheelRest>) {
        self.env.sequences.follow_dispatched_latch(rest, |id| {
            self.driving
                .borrow()
                .as_ref()
                .filter(|driving| driving.position == 0 && driving.sequence.id() == id)
                .map(|driving| Rc::clone(&driving.sequence))
        });
    }

    /// Whether a run of `sequence` moves this leaf now.
    pub(crate) fn runs(&self, sequence: &Rc<ScrollSequence>) -> bool {
        self.driving
            .borrow()
            .as_ref()
            .is_some_and(|driving| driving.run.is_some() && Rc::ptr_eq(&driving.sequence, sequence))
    }

    /// The packets of `sequence` fell quiet, or its latch ended, and left the
    /// leaf between two targets of its snap policy: it settles from rest, as
    /// a run of the sequence. Nothing where something else moves the leaf by
    /// now, or holds it.
    pub(crate) fn settle_wheel(
        self: &Rc<Self>,
        sequence: &Rc<ScrollSequence>,
        failure: &mut FirstPanic,
    ) {
        let leads = self.driving.borrow().as_ref().is_some_and(|driving| {
            driving.position == 0 && Rc::ptr_eq(&driving.sequence, sequence)
        });
        if self.alive.get() && leads && !self.runs_motion() && self.contact().is_none() {
            let _ = self.start_run(sequence, 0, 0.0, self.device_pixel_ratio(), failure);
            // Without frames to run on, the settle that was announced is over at once.
            self.end_activity_at_rest(failure);
        }
    }

    /// Whether a wheel left this leaf between two targets and it is about to
    /// settle: to the user the scroll still goes on, so a press catches it
    /// as it catches the settle.
    pub(crate) fn awaits_settle(&self) -> bool {
        self.driving
            .borrow()
            .as_ref()
            .is_some_and(|driving| driving.run.is_none() && driving.sequence.owes_leaf_settle())
    }

    /// Detach the run the owner drives before new input of `sequence`
    /// stops the controller: the same sequence goes on, another one was
    /// already preempted when `sequence` began.
    pub(crate) fn halt(&self, sequence: &Rc<ScrollSequence>) {
        let mut failure = FirstPanic::new();
        self.drive(
            Some(Driving {
                sequence: Rc::clone(sequence),
                position: 0,
                run: None,
            }),
            &mut failure,
        );
        failure.resume();
    }

    /// Run a notched wheel's eased motion to `target` under `sequence`, from
    /// the shown pixels the controller was reset to. Returns whether it
    /// moves.
    pub(crate) fn animate_wheel(
        self: &Rc<Self>,
        sequence: &Rc<ScrollSequence>,
        target: f64,
        duration: std::time::Duration,
    ) -> bool {
        let mut failure = FirstPanic::new();
        let run = self.attach_run(
            sequence,
            0,
            ScrollCause::UserInput,
            self.fling.value(),
            self.course_to(target, target),
            &mut failure,
        );
        let started = self.fling.animate_to_at_once(
            target,
            Some(duration),
            Rc::new(flui_animation::curves::EASE_OUT),
        );
        let moving = match started {
            Ok(future) if self.fling.status().is_directional() => {
                self.watch_run(&run, &future, None);
                true
            }
            _ => {
                let _ = self.detach_run(&run);
                false
            }
        };
        failure.resume();
        moving
    }

    // -- Drag autoscroll ------------------------------------------------------

    /// One frame of `drag`'s edge autoscroll: `velocity` (logical pixels per
    /// second, physical axes) for `elapsed`, as a
    /// [`SideEffect`](ScrollCause::SideEffect) step of the drag's own
    /// contactless sequence on this leaf (ADR-0211 §8). Returns whether the
    /// drag still scrolls here: the leaf could move that way and the chain
    /// took part of the step (for a frame that carries no time, only the
    /// former).
    pub(crate) fn autoscroll(
        self: &Rc<Self>,
        drag: DragIdentity,
        device: ScrollDevice,
        velocity: Vec2,
        elapsed: std::time::Duration,
    ) -> bool {
        if !self.alive.get() || self.refused() {
            return false;
        }
        let direction = self.to_scroll(velocity);
        let pixels = self.controller.pixels();
        let open = if direction > 0.0 {
            pixels < self.controller.max_scroll_extent()
        } else {
            direction < 0.0 && pixels > self.controller.min_scroll_extent()
        };
        let mut failure = FirstPanic::new();
        let step = velocity * elapsed.as_secs_f64();
        // A leaf at its extent dispatches nothing: the scrollable around it
        // autoscrolls on its own if the drag is near its edge too.
        let scrolling = if !open || step == Vec2::ZERO || !step.x.is_finite() || !step.y.is_finite()
        {
            open
        } else {
            let sequence = self.autoscroll_sequence(drag, device, &mut failure);
            let consumed = sequence.map_or(Vec2::ZERO, |sequence| {
                sequence.dispatch(
                    0,
                    ScrollCause::SideEffect,
                    step,
                    |offer, _| self.take_within_extents(offer, ScrollCause::SideEffect),
                    &mut failure,
                )
            });
            consumed != Vec2::ZERO
        };
        if !scrolling {
            self.end_autoscroll_with(drag, &mut failure);
        }
        failure.resume();
        scrolling
    }

    /// `drag` stopped autoscrolling this leaf: its sequence ends
    /// [`Released`](ScrollEndReason::Released).
    pub(crate) fn end_autoscroll(&self, drag: DragIdentity) {
        let mut failure = FirstPanic::new();
        self.end_autoscroll_with(drag, &mut failure);
        failure.resume();
    }

    fn end_autoscroll_with(&self, drag: DragIdentity, failure: &mut FirstPanic) {
        let ending = {
            let mut autoscroll = self.autoscroll.borrow_mut();
            match autoscroll.as_ref() {
                Some((current, _)) if *current == drag => autoscroll.take(),
                _ => None,
            }
        };
        if let Some((_, sequence)) = ending {
            sequence.finish_input();
            Self::settle(&sequence, ScrollEndReason::Released, failure);
        }
    }

    /// The sequence `drag`'s frames step: the one it began, until something
    /// else ended it, or a new one, which replaces whatever motion the leaf
    /// drives (another drag's autoscroll included).
    fn autoscroll_sequence(
        self: &Rc<Self>,
        drag: DragIdentity,
        device: ScrollDevice,
        failure: &mut FirstPanic,
    ) -> Option<Rc<ScrollSequence>> {
        let current = self
            .autoscroll
            .borrow()
            .as_ref()
            .filter(|(current, sequence)| *current == drag && !sequence.is_ended())
            .map(|(_, sequence)| Rc::clone(sequence));
        if let Some(sequence) = current {
            return Some(sequence);
        }
        let id = self.mint()?;
        let sequence = self.begin_contactless(id, device, failure);
        let outgoing = self.autoscroll.replace(Some((drag, Rc::clone(&sequence))));
        if let Some((_, outgoing)) = outgoing {
            outgoing.finish_input();
            Self::settle(&outgoing, ScrollEndReason::Released, failure);
        }
        Some(sequence)
    }

    /// Move this scrollable by `offer` for `cause`, as far as its extents
    /// admit, and report what moved. From past an extent (a bouncing list
    /// springing back) only motion toward the range is admitted: the offset
    /// never moves against `offer`, never farther than it, and never farther
    /// out.
    fn take_within_extents(&self, offer: Vec2, cause: ScrollCause) -> Vec2 {
        let Some(target) = self.within_extents(offer) else {
            return Vec2::ZERO;
        };
        let pixels = self.controller.pixels();
        self.publish(target, cause);
        self.to_physical(target - pixels)
    }

    /// Where [`take_within_extents`](Self::take_within_extents) would move
    /// the offset for `offer`; none when it would not move.
    fn within_extents(&self, offer: Vec2) -> Option<f64> {
        let delta = self.to_scroll(offer);
        let pixels = self.controller.pixels();
        if delta == 0.0 || !pixels.is_finite() {
            return None;
        }
        // Ordered whatever the extents are: `low <= pixels <= high`.
        let low = self.controller.min_scroll_extent().min(pixels);
        let high = self.controller.max_scroll_extent().max(pixels);
        let target = (pixels + delta).clamp(low, high);
        (target.is_finite() && target != pixels).then_some(target)
    }

    // -- Programmatic and assistive motion ------------------------------------

    /// A controller jump to `target`, as a programmatic step of its own
    /// sequence. Returns `false` when the owner cannot dispatch it. The
    /// controller asks only while no pass runs through this owner; a jump
    /// asked during one waits in its command slot.
    pub(crate) fn jump(self: &Rc<Self>, target: f64) -> bool {
        let mut failure = FirstPanic::new();
        let jumped = self.jump_within(target, &mut failure);
        failure.resume();
        jumped
    }

    fn jump_within(self: &Rc<Self>, target: f64, failure: &mut FirstPanic) -> bool {
        if !self.alive.get() {
            return false;
        }
        let Some(id) = self.mint() else {
            return false;
        };
        let sequence = self.begin_programmatic(id, failure);
        sequence.finish_input();
        self.step_to(&sequence, ScrollCause::Programmatic, target, failure);
        Self::settle(&sequence, ScrollEndReason::Released, failure);
        true
    }

    /// Service what the controller queued: an `animate_to` runs as a
    /// programmatic sequence, a jump asked during a pass lands. Nothing
    /// while a pass through this owner runs: its end services the slot.
    pub(crate) fn service_pending_command(self: &Rc<Self>) {
        let mut failure = FirstPanic::new();
        self.service_deferred(&mut failure);
        failure.resume();
    }

    fn service_command(self: &Rc<Self>, command: PendingScrollCommand, failure: &mut FirstPanic) {
        let _ = self.catch_up(failure);
        if let PendingScrollCommand::JumpTo { target_pixels } = command {
            // The jump ends the run the owner drives before its own
            // sequence starts; live input goes on from the new offset.
            self.stop_fling(failure);
            let target = target_pixels.clamp(
                self.controller.min_scroll_extent(),
                self.controller.max_scroll_extent(),
            );
            if !self.jump_within(target, failure) {
                self.writer()
                    .set_pixels(target, OffsetWriteCause::Programmatic);
            }
            return;
        }
        let PendingScrollCommand::AnimateTo {
            target_pixels,
            asked_pixels,
            ..
        } = &command
        else {
            let _ = self.serve_controller_command(command, failure);
            return;
        };
        let (target, asked) = (*target_pixels, *asked_pixels);
        let Some(id) = self.mint() else {
            let _ = self.serve_controller_command(command, failure);
            return;
        };
        let sequence = self.begin_programmatic(id, failure);
        sequence.finish_input();
        let run = self.attach_run(
            &sequence,
            0,
            ScrollCause::Programmatic,
            self.controller.pixels(),
            self.course_to(target, asked),
            failure,
        );
        match self.serve_controller_command(command, failure) {
            Some(future) => self.watch_run(&run, &future, None),
            None => {
                if self.detach_run(&run).is_some() {
                    Self::settle(&sequence, ScrollEndReason::Released, failure);
                }
            }
        }
    }

    /// The controller serves `command` on the fling controller; a run it
    /// starts scrolls, with no direction of the user, until its settle ends
    /// the activity.
    fn serve_controller_command(
        &self,
        command: PendingScrollCommand,
        failure: &mut FirstPanic,
    ) -> Option<AnimationRunFuture> {
        let run = self.controller.service_command(command, &self.fling)?;
        self.env.activity.raise(&self.controller, failure);
        Some(run)
    }

    /// Stop the run the owner drives; its sequence ends
    /// [`Preempted`](ScrollEndReason::Preempted).
    fn stop_motion(&self, failure: &mut FirstPanic) {
        let running = self
            .driving
            .borrow()
            .as_ref()
            .is_some_and(|driving| driving.run.is_some());
        if running {
            self.drive(None, failure);
        }
        self.stop_fling(failure);
    }

    /// Stop the controller's run. A stop of a running controller settles
    /// it, and the settled status runs the scrollable's activity end and
    /// its listeners, user code that runs contained in `failure`.
    fn stop_fling(&self, failure: &mut FirstPanic) {
        let _: Option<()> = failure.contain(|| {
            let _ = self.fling.stop();
        });
    }

    /// An assistive scroll action or a reveal moving this leaf to `target`
    /// (clamped to the extents), then settling through the physics as a
    /// release from rest would. A reveal asked while a pass through this
    /// owner runs is a request like a controller jump: it waits in the
    /// command slot and lands when the pass returns.
    ///
    /// Performed where the leaf leaves for another resting place, however far of the asked way that is, where
    /// it stands at `target` or stops there, and where the request waits. Not performed where it is refused,
    /// for a step further than the end it stands at, and for one a snap policy would take back.
    pub(crate) fn move_to(
        self: &Rc<Self>,
        target: f64,
        cause: ScrollCause,
        device_pixel_ratio: DevicePixelRatio,
    ) -> ActionOutcome {
        if !self.alive.get() || !target.is_finite() {
            return ActionOutcome::NotPerformed;
        }
        if cause == ScrollCause::Programmatic && self.in_pass() {
            return ActionOutcome::performed_if(self.controller.jump_to(target).is_ok());
        }
        if self.refused() {
            return ActionOutcome::NotPerformed;
        }
        let mut failure = FirstPanic::new();
        let did = self.move_to_with(target, cause, device_pixel_ratio, &mut failure);
        failure.resume();
        did
    }

    /// The offset the run the owner drives takes this leaf to, in the viewport as it is now. `None` where
    /// nothing runs, for a fling, whose end its physics finds, and for a run being stopped: a listener the
    /// stop calls finds the leaf where it is.
    pub(crate) fn heading(&self) -> Option<f64> {
        let driving = self.driving.borrow();
        let run = driving.as_ref()?.run.as_ref()?;
        self.heading_of(run)
    }

    /// The offset a notched wheel's eased run takes this leaf to, while it is live.
    pub(crate) fn notch_heading(&self) -> Option<f64> {
        let driving = self.driving.borrow();
        let run = driving.as_ref()?.run.as_ref()?;
        let is_notch = run.cause == ScrollCause::UserInput && matches!(run.course, Course::To(_));
        is_notch.then(|| self.heading_of(run)).flatten()
    }

    fn heading_of(&self, run: &RunTag) -> Option<f64> {
        if !self.fling.is_animating() {
            return None;
        }
        let (target, viewport) = run.aim()?;
        let position = self.controller.position();
        let target = position.offset_from_viewport(target, viewport);
        Some(target.clamp(position.min_scroll_extent(), position.max_scroll_extent()))
    }

    /// Where this leaf comes to rest if nothing else moves it: on the target it settles to, or where a release
    /// from the offset it is taken to, or from the one it is at, leaves it.
    pub(crate) fn comes_to_rest_at(&self, device_pixel_ratio: DevicePixelRatio) -> f64 {
        let settling = self.driving.borrow().as_ref().and_then(|driving| {
            let run = driving.run.as_ref()?;
            run.release().and_then(|_| self.heading_of(run))
        });
        settling.unwrap_or_else(|| {
            let offset = self.heading().unwrap_or_else(|| self.controller.pixels());
            self.rests_at(offset, device_pixel_ratio)
        })
    }

    /// Where a release from rest at `offset` leaves this leaf.
    pub(crate) fn rests_at(&self, offset: f64, device_pixel_ratio: DevicePixelRatio) -> f64 {
        let position = self.controller.position();
        let offset = offset.clamp(position.min_scroll_extent(), position.max_scroll_extent());
        self.snap().map_or(offset, |snap| {
            let mut metrics =
                ScrollMetrics::from(&position).with_device_pixel_ratio(device_pixel_ratio);
            metrics.pixels = offset;
            snap_target(&*snap, &metrics, 0.0, offset)
        })
    }

    fn move_to_with(
        self: &Rc<Self>,
        target: f64,
        cause: ScrollCause,
        device_pixel_ratio: DevicePixelRatio,
        failure: &mut FirstPanic,
    ) -> ActionOutcome {
        let in_motion = self.runs_motion() || self.fling.is_animating();
        if cause == ScrollCause::Programmatic {
            // A reveal stops the motion even where the target already shows.
            self.stop_motion(failure);
        }
        let position = self.controller.position();
        let asked = target;
        let target = target.clamp(position.min_scroll_extent(), position.max_scroll_extent());
        let old = self.controller.pixels();
        let Some(rest) = failure.contain(|| self.rests_at(target, device_pixel_ratio)) else {
            return ActionOutcome::NotPerformed;
        };
        let stays = (rest - old).abs() < AT_TARGET;
        // One stopped between two targets settles, below, on the one a release there would.
        if stays || target == old && !in_motion {
            let there = (asked - old).abs() < AT_TARGET;
            if there && in_motion && cause != ScrollCause::Programmatic {
                self.stop_motion(failure);
            }
            return ActionOutcome::performed_if(there);
        }
        // A reveal is its own sequence even inside a pointer dispatch; an
        // assistive action names the one its runtime began.
        let sequence = if cause == ScrollCause::Programmatic {
            let Some(id) = self.mint() else {
                return ActionOutcome::NotPerformed;
            };
            self.begin_programmatic(id, failure)
        } else {
            let Some(id) = self.dispatched_or_mint() else {
                return ActionOutcome::NotPerformed;
            };
            self.preempt_handoff(Some(id), failure);
            self.begin_contactless(id, ScrollDevice::Assistive, failure)
        };
        sequence.finish_input();
        self.stop_fling(failure);
        self.env
            .activity
            .step(&self.controller, target - old, failure);
        self.step_to(&sequence, cause, target, failure);
        if self.start_run(&sequence, 0, 0.0, device_pixel_ratio, failure) != RunStart::Running {
            Self::settle(&sequence, ScrollEndReason::Released, failure);
            self.end_pulse_at_rest(failure);
        }
        ActionOutcome::Performed
    }

    // -- Keyboard -----------------------------------------------------------

    /// A key moved this scrollable to `target` (clamped to the extents):
    /// a press begins a keyboard sequence of its own, an auto-repeat of the
    /// same key continues it, and either way the step settles through the
    /// physics as a release from rest would. Returns what moved, so a
    /// scrollable at the end of its range lets the key bubble to the
    /// enclosing one.
    pub(crate) fn key_scroll(
        self: &Rc<Self>,
        code: Code,
        auto_repeat: bool,
        target: f64,
        device_pixel_ratio: DevicePixelRatio,
    ) -> MoveOutcome {
        if !self.alive.get() || !target.is_finite() || self.refused() {
            return MoveOutcome::Unmoved;
        }
        let position = self.controller.position();
        let target = target.clamp(position.min_scroll_extent(), position.max_scroll_extent());
        let old = self.controller.pixels();
        // Under a policy that steps, a key on the way of a notch still counts:
        // it takes the leaf back to where it stands.
        if target == old
            && (self.step_from(old, 0) == ItemStep::Distance
                || self.notch_heading().is_none_or(|heading| heading == old))
        {
            return MoveOutcome::Unmoved;
        }
        let mut failure = FirstPanic::new();
        let held = self.keyboard.borrow().clone();
        let sequence = match held {
            Some(held) if auto_repeat && held.code == code && !held.sequence.is_ended() => {
                held.sequence
            }
            previous => {
                if let Some(previous) = previous {
                    previous.sequence.finish_input();
                    Self::settle(&previous.sequence, ScrollEndReason::Released, &mut failure);
                }
                let Some(id) = self.mint() else {
                    failure.resume();
                    return MoveOutcome::Unmoved;
                };
                self.preempt_handoff(Some(id), &mut failure);
                let sequence = self.begin_contactless(id, ScrollDevice::Keyboard, &mut failure);
                *self.keyboard.borrow_mut() = Some(KeyHold {
                    code,
                    sequence: Rc::clone(&sequence),
                });
                sequence
            }
        };
        self.stop_fling(&mut failure);
        self.env
            .activity
            .step(&self.controller, target - old, &mut failure);
        self.step_to(&sequence, ScrollCause::UserInput, target, &mut failure);
        let outcome = if self.start_run(&sequence, 0, 0.0, device_pixel_ratio, &mut failure)
            == RunStart::Running
        {
            MoveOutcome::Settling
        } else {
            self.end_pulse_at_rest(&mut failure);
            MoveOutcome::Moved
        };
        failure.resume();
        outcome
    }

    /// `code` was released: the keyboard sequence it held ends once its
    /// last run comes to rest.
    pub(crate) fn key_released(&self, code: Code) {
        let held = self.keyboard.borrow().clone();
        let Some(held) = held.filter(|held| held.code == code) else {
            return;
        };
        self.keyboard.borrow_mut().take();
        let mut failure = FirstPanic::new();
        held.sequence.finish_input();
        Self::settle(&held.sequence, ScrollEndReason::Released, &mut failure);
        failure.resume();
    }

    // -- Contacts -----------------------------------------------------------

    /// A press on this scrollable while it moves (ADR-0208 rule 4): the
    /// press's sequence takes over and stops the motion.
    pub(crate) fn hold(self: &Rc<Self>, id: Option<InputSequenceId>, kind: PointerKind) {
        let mut failure = FirstPanic::new();
        // Before the stop, whose listeners read it.
        self.controller.writer().hold();
        let device = ScrollDevice::Pointer { kind, device: None };
        if let Some(sequence) = self.begin_contact_with(id, device, &mut failure) {
            sequence.set_held(true);
        }
        self.stop_fling(&mut failure);
        failure.resume();
    }

    /// The hold ended. A lifted press settles the stopped position through
    /// the physics (a pager stopped between pages lands on one); a press
    /// another scrollable's drag took ends the sequence
    /// [`ArenaLost`](ScrollEndReason::ArenaLost) once this scrollable's own
    /// drag lost too. The scroll activity ends unless the owner drives a
    /// run now: its settle, or motion reentrant code started instead.
    pub(crate) fn hold_ended(self: &Rc<Self>, end: HoldEnd, device_pixel_ratio: DevicePixelRatio) {
        let mut failure = FirstPanic::new();
        let Some(sequence) = self.contact().filter(|sequence| sequence.is_held()) else {
            self.end_activity_at_rest(&mut failure);
            failure.resume();
            return;
        };
        sequence.set_held(false);
        let is_open = end == HoldEnd::Yielded && !sequence.is_drag_lost();
        match end {
            HoldEnd::Lifted => sequence.release(Vec2::ZERO, &mut failure),
            // This scrollable's own drag may take the contact next and stop
            // the settle; until its drag lost too, the sequence stays live.
            HoldEnd::Yielded => {
                if sequence.is_drag_lost() {
                    sequence.cancel_contact();
                    sequence.set_end_reason(ScrollEndReason::ArenaLost);
                }
            }
            _ => sequence.cancel_contact(),
        }
        // Without a run of its own (none to start, or reentrant code took
        // over) the sequence ends now, unless its contact is still live.
        if self.start_run(&sequence, 0, 0.0, device_pixel_ratio, &mut failure) != RunStart::Running
        {
            Self::settle(&sequence, sequence.end_reason(), &mut failure);
        }
        if !is_open {
            self.end_activity_at_rest(&mut failure);
        } else if !self.runs_motion() {
            // The press still holds the content: this scrollable's drag takes it next, or loses it.
            self.env.activity.end(&self.controller, &mut failure);
        }
        failure.resume();
    }

    /// This scrollable's drag lost the contact before it started.
    pub(crate) fn drag_lost(&self) {
        let Some(sequence) = self.contact() else {
            return;
        };
        sequence.set_drag_lost();
        if !sequence.is_held() {
            sequence.cancel_contact();
            sequence.set_end_reason(ScrollEndReason::ArenaLost);
            let mut failure = FirstPanic::new();
            Self::settle(&sequence, ScrollEndReason::ArenaLost, &mut failure);
            let _: Option<()> = failure.contain(|| self.controller.writer().release_hold());
            failure.resume();
        }
    }

    /// The drag of the live contact ended: a completed one releases at
    /// `physical` velocity and flings, a cancelled one settles from rest.
    /// The scroll activity ends unless the owner drives a run now: its
    /// fling, or motion reentrant code started instead.
    pub(crate) fn drag_ended(
        self: &Rc<Self>,
        completed: bool,
        physical: Vec2,
        device_pixel_ratio: DevicePixelRatio,
    ) {
        let mut failure = FirstPanic::new();
        let Some(sequence) = self.contact() else {
            self.end_activity_at_rest(&mut failure);
            failure.resume();
            return;
        };
        let velocity = if completed {
            sequence.release(physical, &mut failure);
            // An ancestor that holds this axis settles with the velocity
            // instead; this leaf only comes to rest.
            if sequence.held_above(self.axis_index()) {
                0.0
            } else {
                self.to_scroll(physical)
            }
        } else {
            sequence.cancel_contact();
            0.0
        };
        // Without a run of its own (none to start, or reentrant code took
        // over) the sequence ends now.
        if self.start_run(&sequence, 0, velocity, device_pixel_ratio, &mut failure)
            != RunStart::Running
        {
            Self::settle(&sequence, sequence.end_reason(), &mut failure);
        }
        self.end_activity_at_rest(&mut failure);
        failure.resume();
    }
}

/// How near an offset, in logical pixels, a leaf stands to be there already: one a platform sends back has been
/// through its own units.
pub(crate) const AT_TARGET: f64 = 1e-3;

/// What an assistive move or a reveal did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoveOutcome {
    /// The target was the shown offset, or the move was refused.
    Unmoved,
    /// The offset moved and rests.
    Moved,
    /// The offset moved and a settle run started.
    Settling,
}
