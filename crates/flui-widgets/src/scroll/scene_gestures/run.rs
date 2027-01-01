//! The scene's inertia: the friction run of a release velocity and the spring
//! that returns an overshoot to its bounds.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_animation::{
    Animation, AnimationController, AnimationRegistry, FrictionSimulation, Simulation,
};
use flui_foundation::Listenable;
use flui_foundation::geometry::{Offset, Size, Vec2};
use flui_foundation::panic::FirstPanic;
use flui_scheduler::PostFrameHandle;

use super::controller::{RouteFrom, Running, SceneController, SceneMove, SceneRoute};
use super::mounted::MountedScene;
use super::rules::SceneRules;
use super::stretch::SceneStretch;
use crate::scroll::nested::{ScrollCause, ScrollEndReason, ScrollSequence};

/// What a run of the scene's motion controller drives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Motion {
    /// Inertia: a friction run of the focal velocity; its value is the
    /// distance travelled.
    Friction,
    /// The stretch shown at a release coming back; the run's value is the
    /// fraction of it left.
    Release(SceneStretch),
    /// A fling the boundary stopped at `velocity` (viewport pixels per
    /// second): the scene overshoots past the bound and comes back; the
    /// run's value is the overshoot in pixels.
    Overshoot(Offset<f64>),
    /// A route the application asked for; the run's value is the share of its time.
    Route,
}

impl Motion {
    /// Whether the scene is on its way to another place, rather than back inside its bounds. A
    /// press stops it.
    const fn travels(self) -> bool {
        matches!(self, Self::Friction | Self::Route)
    }
}

/// A way the application sent the scene, for as long as a run takes it there.
pub(super) struct Trip<P> {
    from: RouteFrom<P>,
    /// Where the scene was.
    start: P,
    route: RefCell<SceneRoute<P>>,
    end: Cell<P>,
}

impl<P: Copy> Trip<P> {
    pub(super) fn new(from: RouteFrom<P>, start: P, size: Size<f64>) -> Self {
        let route = from(start, size);
        let end = Cell::new(route.at(1.0));
        Self {
            from,
            start,
            route: RefCell::new(route),
            end,
        }
    }

    /// The end as it was given, whatever the route makes of its last step.
    fn at(&self, share: f64) -> P {
        if share >= 1.0 {
            return self.end.get();
        }
        // Taken out: a route is code of the application.
        let route = self.route.borrow().clone();
        route.at(share)
    }

    /// The same way in a view of another size.
    fn fit(&self, size: Size<f64>) {
        let route = (self.from)(self.start, size);
        self.end.set(route.at(1.0));
        let outgoing = self.route.replace(route);
        drop(outgoing);
    }
}

/// A clock: goes from 0 to 1 in so many seconds.
#[derive(Debug, Clone, Copy)]
struct Share {
    seconds: f64,
}

impl Simulation for Share {
    fn x(&self, time: f64) -> f64 {
        (time / self.seconds).clamp(0.0, 1.0)
    }

    fn dx(&self, time: f64) -> f64 {
        if self.is_done(time) {
            0.0
        } else {
            self.seconds.recip()
        }
    }

    fn is_done(&self, time: f64) -> bool {
        time >= self.seconds
    }
}

/// The scene's own motion: its inertia, its steps dispatched under the
/// sequence that released it, and its snap-backs.
#[derive(Debug)]
pub(super) struct SceneRun<R: SceneRules> {
    pub(super) controller: AnimationController,
    pub(super) run: RefCell<Option<Rc<LiveRun<R>>>>,
    /// The registry the motion ticks in; the driven controller owns the seat.
    pub(super) clock: RefCell<Option<AnimationRegistry>>,
    pub(super) clock_bound: Cell<bool>,
    pub(super) closed: Cell<bool>,
}

impl<R: SceneRules> SceneRun<R> {
    pub(super) fn new(controller: AnimationController) -> Self {
        Self {
            controller,
            run: RefCell::new(None),
            clock: RefCell::new(None),
            clock_bound: Cell::new(false),
            closed: Cell::new(false),
        }
    }

    /// Stop the run; its sequence ends for `reason`.
    pub(super) fn stop(&self, reason: ScrollEndReason) {
        let outgoing = self.run.borrow_mut().take();
        if let Some(run) = outgoing {
            // It stops the clock before anybody hears of the end: the clock may be another run's
            // after that.
            run.finish(reason);
        }
    }

    /// The gesture under way was taken away: what the scene does by itself goes no further. A
    /// route ends where it is, as at any gesture.
    pub(super) fn cancel(&self) {
        let on_a_route = (self.run.borrow().as_ref()).is_some_and(|run| run.trip.is_some());
        self.stop(if on_a_route {
            ScrollEndReason::Preempted
        } else {
            ScrollEndReason::Cancelled
        });
    }

    /// Whether a run would get frames now.
    pub(super) fn ticks(&self) -> bool {
        !self.closed.get()
            && self.clock_bound.get()
            && self
                .clock
                .borrow()
                .as_ref()
                .is_some_and(AnimationRegistry::is_advancing)
    }

    /// Whether a run can start.
    fn admits(&self) -> bool {
        !self.closed.get() && self.clock_bound.get()
    }

    /// Coast at `velocity` (viewport pixels per second) as `sequence`'s
    /// motion; a native pinch's run has no sequence. A run that cannot start
    /// ends the sequence at once. A boundary that stops the run turns it
    /// into an overshoot.
    pub(super) fn start(
        &self,
        core: &Rc<MountedScene<R>>,
        velocity: Offset<f64>,
        sequence: Option<Rc<ScrollSequence>>,
    ) {
        (core.controller()).hand_over(|| self.coast(core, velocity, sequence));
    }

    fn coast(
        &self,
        core: &Rc<MountedScene<R>>,
        velocity: Offset<f64>,
        sequence: Option<Rc<ScrollSequence>>,
    ) {
        let mut failure = FirstPanic::new();
        let is_free = is_freed(core, &mut failure);
        let speed = velocity.dx.hypot(velocity.dy);
        let view = core.view();
        // It rests half a pixel of the display before its end, as a list does (ADR-0415 §5): what
        // the friction has left would keep frames coming for seconds and move nothing.
        let simulation = FrictionSimulation::try_new(0.1, 0.0, speed, core.rest_tolerance());
        let (Some(post_frame), Some(view), Ok(simulation), true) = (
            core.post_frame.borrow().clone(),
            view,
            simulation,
            is_free && speed.is_finite() && speed > 0.0 && self.admits(),
        ) else {
            no_run(sequence.as_ref(), failure);
            return;
        };
        // Ten percent of the release speed remains after one second. The
        // library simulation supplies finite admission and its rest threshold.
        let direction = velocity / speed;
        let ahead = core.ahead(direction * simulation.x(f64::INFINITY), view);
        let live = Rc::new(Cell::new(true));
        let blocked = Rc::new(Cell::new(None));
        let travelled = Rc::new(Cell::new(0.0_f64));
        let animation = self.controller.clone();
        let weak = Rc::downgrade(core);
        let (step_sequence, step_live, step_blocked) =
            (sequence.clone(), Rc::clone(&live), Rc::clone(&blocked));
        let listener = self.controller.listen(Rc::new(move || {
            if !step_live.get() {
                return;
            }
            let Some(core) = weak.upgrade() else {
                return;
            };
            let distance = animation.value();
            if !distance.is_finite() {
                return;
            }
            let step = direction * (distance - travelled.replace(distance));
            if step == Offset::ZERO {
                return;
            }
            let available = Vec2::new(-step.dx, -step.dy);
            let consume = |offer| core.consume(offer, [false, false]);
            let consumed = match &step_sequence {
                Some(sequence) => {
                    let mut failure = FirstPanic::new();
                    let consumed = sequence.dispatch(
                        0,
                        ScrollCause::SideEffect,
                        available,
                        |offer, _| consume(offer),
                        &mut failure,
                    );
                    failure.resume();
                    consumed
                }
                None => consume(available),
            };
            // An axis the boundary stopped overshoots with what the run
            // still carried on it.
            let stopped =
                |offered: f64, taken: f64| offered != 0.0 && taken.abs() < offered.abs() - 1e-9;
            let speed = animation.velocity();
            let overshoot = Offset::new(
                if stopped(available.x, consumed.x) {
                    direction.dx * speed
                } else {
                    0.0
                },
                if stopped(available.y, consumed.y) {
                    direction.dy * speed
                } else {
                    0.0
                },
            );
            if overshoot != Offset::ZERO && overshoot.is_finite() {
                step_blocked.set(Some(overshoot));
                let _ = animation.stop();
            } else if consumed == Vec2::ZERO {
                let _ = animation.stop();
            }
        }));
        let scene = core.controller();
        let run = LiveRun {
            listener: Cell::new(Some(listener)),
            mover: Cell::new(Some(scene.begin_run(ahead))),
            scene,
            view: Cell::new(view),
            core: Rc::downgrade(core),
            post_frame,
            animation: self.controller.clone(),
            live,
            sequence,
            motion: Motion::Friction,
            trip: None,
            inside: None,
            blocked,
        };
        self.launch(run, simulation);
    }

    /// Keep `run` and let it go by `simulation`.
    fn launch(&self, run: LiveRun<R>, simulation: impl Simulation + 'static) {
        let run = Rc::new(run);
        let outgoing = self.run.replace(Some(Rc::clone(&run)));
        drop(outgoing);
        let running: Weak<LiveRun<R>> = Rc::downgrade(&run);
        run.scene.set_active_run(running);
        Rc::clone(&run).schedule();
        if run.live.get() {
            let _ = self.controller.animate_with(simulation);
        }
    }

    /// Go along `trip` from the place the scene is at in a view of `view`. Without a clock the
    /// scene is at its end at once.
    pub(super) fn travel(&self, core: &Rc<MountedScene<R>>, trip: Trip<R::Place>, view: Size<f64>) {
        let seconds = trip.route.borrow().lasts().as_secs_f64();
        let post_frame = core.post_frame.borrow().clone();
        let scene = core.controller();
        let (Some(post_frame), true) = (post_frame, seconds > 0.0 && self.admits()) else {
            scene.move_to(trip.end.get());
            return;
        };
        let live = Rc::new(Cell::new(true));
        let animation = self.controller.clone();
        let weak = Rc::downgrade(core);
        let trip = Rc::new(trip);
        let (step_live, step_trip) = (Rc::clone(&live), Rc::clone(&trip));
        let listener = self.controller.listen(Rc::new(move || {
            if step_live.get()
                && let Some(core) = weak.upgrade()
            {
                let place = step_trip.at(animation.value());
                core.controller().move_to(place);
            }
        }));
        let run = LiveRun {
            listener: Cell::new(Some(listener)),
            mover: Cell::new(Some(scene.begin_run(Some(trip.end.get())))),
            scene,
            view: Cell::new(view),
            core: Rc::downgrade(core),
            post_frame,
            animation: self.controller.clone(),
            live,
            sequence: None,
            motion: Motion::Route,
            trip: Some(trip),
            inside: None,
            blocked: Rc::new(Cell::new(None)),
        };
        self.launch(run, Share { seconds });
    }

    /// Bring the scene back inside its bounds: the stretch a release left,
    /// or the overshoot of a fling the boundary stopped. Without a clock the
    /// scene is back at once. The run is `sequence`'s last.
    pub(super) fn snap_back(
        &self,
        core: &Rc<MountedScene<R>>,
        motion: Motion,
        sequence: Option<Rc<ScrollSequence>>,
    ) {
        (core.controller()).hand_over(|| self.come_back(core, motion, sequence));
    }

    fn come_back(
        &self,
        core: &Rc<MountedScene<R>>,
        motion: Motion,
        sequence: Option<Rc<ScrollSequence>>,
    ) {
        let mut failure = FirstPanic::new();
        let is_free = is_freed(core, &mut failure);
        let simulation = match motion {
            Motion::Release(_) => super::stretch::release_run(),
            Motion::Overshoot(velocity) => {
                super::stretch::overshoot_run(velocity.dx.hypot(velocity.dy))
            }
            Motion::Friction | Motion::Route => return,
        };

        let (Some(post_frame), Some(view), Ok(simulation), true) = (
            core.post_frame.borrow().clone(),
            core.view(),
            simulation,
            is_free && self.admits(),
        ) else {
            if !core.controller().is_running() {
                failure.contain(|| core.rest());
            }
            no_run(sequence.as_ref(), failure);
            return;
        };
        let live = Rc::new(Cell::new(true));
        let animation = self.controller.clone();
        let weak = Rc::downgrade(core);
        let step_live = Rc::clone(&live);
        let listener = self.controller.listen(Rc::new(move || {
            if !step_live.get() {
                return;
            }
            let Some(core) = weak.upgrade() else {
                return;
            };
            let value = animation.value();
            if !value.is_finite() {
                return;
            }
            let stretch = match motion {
                Motion::Release(stretch) => stretch.scaled(value.clamp(0.0, 1.0)),
                Motion::Overshoot(velocity) => {
                    let speed = velocity.dx.hypot(velocity.dy);
                    SceneStretch {
                        pan: velocity / speed * value.max(0.0),
                        ..SceneStretch::default()
                    }
                }
                Motion::Friction | Motion::Route => return,
            };
            let _ = core.show_stretch(stretch);
        }));
        let scene = core.controller();
        let inside = core.base();
        let run = LiveRun {
            listener: Cell::new(Some(listener)),
            mover: Cell::new(Some(scene.begin_run(Some(inside)))),
            scene,
            view: Cell::new(view),
            core: Rc::downgrade(core),
            post_frame,
            animation: self.controller.clone(),
            live,
            sequence,
            motion,
            trip: None,
            inside: Some(inside),
            blocked: Rc::new(Cell::new(None)),
        };
        self.launch(run, simulation);
    }

    pub(super) fn close(&self) {
        self.closed.set(true);
        self.clock_bound.set(false);
        self.stop(ScrollEndReason::Cancelled);
    }
}

/// Ends what moves the scene of `core`, for a run of its own. `false` where the run is not to
/// begin: who heard of that end panicked, or sent the scene elsewhere.
fn is_freed<R: SceneRules>(core: &MountedScene<R>, failure: &mut FirstPanic) -> bool {
    failure.contain(|| core.end_runs());
    !failure.is_held() && !core.controller().is_running()
}

/// Ends `sequence`, which no run goes on with, and then lets a panic held in `failure` go on.
fn no_run(sequence: Option<&Rc<ScrollSequence>>, mut failure: FirstPanic) {
    if let Some(sequence) = sequence {
        sequence.end(ScrollEndReason::Released, &mut failure);
    }
    failure.resume();
}

/// Completed layout validates the immutable limits before the next motion tick.
/// Publication remains on the AnimationRegistry listener, before build and paint.
pub(super) struct LiveRun<R: SceneRules> {
    /// Detached with the run; `None` after. A cell because the run detaches
    /// through a shared reference.
    pub(super) listener: Cell<Option<flui_foundation::Subscription>>,
    /// Says that the scene moves until the run detaches.
    pub(super) mover: Cell<Option<SceneMove<R::Place>>>,
    /// What it moves: a view may be given another scene while it runs.
    scene: SceneController<R::Place>,
    /// The size the run was made for.
    view: Cell<Size<f64>>,
    pub(super) core: Weak<MountedScene<R>>,
    pub(super) post_frame: PostFrameHandle,
    pub(super) animation: AnimationController,
    pub(super) live: Rc<Cell<bool>>,
    pub(super) sequence: Option<Rc<ScrollSequence>>,
    pub(super) motion: Motion,
    /// Where a [`Motion::Route`] goes.
    trip: Option<Rc<Trip<R::Place>>>,
    /// The place inside the bounds that a way back comes to.
    inside: Option<R::Place>,
    /// The velocity a boundary stopped a friction run with.
    pub(super) blocked: Rc<Cell<Option<Offset<f64>>>>,
}

impl<R: SceneRules> std::fmt::Debug for LiveRun<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveRun")
            .field("live", &self.live.get())
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

impl<R: SceneRules> Running for LiveRun<R> {
    fn is_live(&self) -> bool {
        self.live.get()
    }

    fn travels(&self) -> bool {
        self.motion.travels()
    }

    fn coasts(&self) -> bool {
        self.motion == Motion::Friction
    }

    fn retire(&self) {
        self.finish(if self.motion.travels() {
            ScrollEndReason::Preempted
        } else {
            // Nothing goes on from the stretch it was taking back.
            ScrollEndReason::Cancelled
        });
    }
}

impl<R: SceneRules> LiveRun<R> {
    /// Whether the run goes on as the rules of its view change: a route is the application's, and
    /// is fitted to another size at the next frame.
    pub(super) fn outlives_its_rules(&self) -> bool {
        self.trip.is_some()
    }

    /// Detach the run once.
    fn detach(&self) {
        if self.live.replace(false) {
            drop(self.listener.take());
            let _ = self.animation.stop();
            drop(self.mover.take());
        }
    }

    /// End the run once: detach it and end its sequence for `reason`. Where
    /// nothing else takes the scene a snap-back leaves it inside its bounds,
    /// and a route at its end.
    pub(super) fn finish(&self, reason: ScrollEndReason) {
        if !self.live.get() {
            return;
        }
        let mut failure = FirstPanic::new();
        failure.contain(|| {
            self.scene.hand_over(|| {
                self.detach();
                if reason == ScrollEndReason::Preempted {
                    return;
                }
                if let Some(trip) = &self.trip {
                    self.scene.move_to(trip.end.get());
                } else if let Some(inside) = self.inside {
                    match self.core.upgrade() {
                        Some(core) if core.controller().ptr_eq(&self.scene) => core.rest(),
                        // The view shows another scene now, and no stretch of this one.
                        core => {
                            if let Some(core) = core {
                                core.relax();
                            }
                            self.scene.move_to(inside);
                        }
                    }
                }
            });
        });
        // The scrollables around hear of the end, whatever a listener of the scene did.
        if let Some(sequence) = &self.sequence {
            sequence.end(reason, &mut failure);
        }
        failure.resume();
    }

    pub(super) fn schedule(self: Rc<Self>) {
        let handle = self.post_frame.clone();
        let pending = Rc::downgrade(&self);
        if handle
            .schedule(move |_| {
                if let Some(run) = pending.upgrade() {
                    run.tick();
                }
            })
            .is_err()
        {
            self.finish(ScrollEndReason::Cancelled);
        }
    }

    pub(super) fn tick(self: Rc<Self>) {
        if !self.live.get() {
            return;
        }
        let core = self.core.upgrade();
        let view = core.as_ref().and_then(|core| core.view());
        if view != Some(self.view.get()) {
            let (Some(trip), Some(view)) = (&self.trip, view) else {
                self.finish(ScrollEndReason::Cancelled);
                return;
            };
            self.view.set(view);
            let mut failure = FirstPanic::new();
            failure.contain(|| {
                trip.fit(view);
                if self.live.get() {
                    let end = trip.end.get();
                    (self.scene).hand_over(|| self.scene.set_run_target(Some(end)));
                }
            });
            if failure.is_held() {
                // The run goes on by the route it has, or is at its end.
                if self.animation.is_animating() {
                    self.schedule();
                } else {
                    failure.contain(|| self.finish(ScrollEndReason::Released));
                }
                failure.resume();
                return;
            }
        }
        if let Some(velocity) = self.blocked.take()
            && let Some(core) = core
        {
            // The boundary stopped the coast: the same sequence overshoots.
            self.scene.hand_over(|| {
                self.detach();
                let sequence = self.sequence.clone();
                core.run
                    .snap_back(&core, Motion::Overshoot(velocity), sequence);
            });
            return;
        }
        if self.animation.is_animating() {
            self.schedule();
        } else {
            self.finish(ScrollEndReason::Released);
        }
    }
}
