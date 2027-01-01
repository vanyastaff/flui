//! A motion that repeats for as long as its widget shows it, moved by the raster side where it can
//! be.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_animation::{Animation, AnimationController, DrivenController, MotionPolicy, RepeatMode};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{Listenable, Subscription};
use flui_layer::{RepeatTrack, TrackTime};
use flui_view::environment::MediaQuery;
use flui_view::prelude::BuildContext;
use flui_view::{RebuildHandle, RebuildReason};

use super::color_motion::MotionScope;
use crate::TickerMode;

/// The phase of a motion that repeats: a spinner's turn, the sweep of a band of light.
///
/// While the frame clock runs at its own rate the motion is stated once, as a [`RepeatTrack`]
/// ([`track`](Self::track)): the raster side draws every frame of it, the tree draws none and may
/// sleep, and a busy one does not stop it. Under a clock slowed or paused, reduced motion, or with
/// no UI runtime an [`AnimationController`] runs it, as [`phase`](Self::phase) says. It changes
/// between the two as the clock does, at the phase shown, and has the widget rebuilt then, to
/// paint by the one that holds. What the widget itself changes ([`run`](Self::run),
/// [`set_period`](Self::set_period)) shows with its next build.
///
/// The state that owns it
/// - calls [`follow`](Self::follow) from `init_state` and `did_change_dependencies`;
/// - says by [`run`](Self::run) whether the motion runs;
/// - in `build` hands its painter how the motion [shows](Self::shown): by the [`track`](Self::track),
///   by the [`phase`](Self::phase) to repaint by where there is none, or still.
///
/// Under a [`TickerMode`] that is off and reduced motion a widget shows
/// something that stands still, as the phase would stay where it is.
///
/// ```
/// use std::time::Duration;
///
/// use flui_view::prelude::*;
/// use flui_widgets::{MotionScope, RepeatingMotion};
///
/// struct SpinnerState {
///     turn: RepeatingMotion,
/// }
///
/// impl SpinnerState {
///     fn new(ctx: &dyn LifecycleContext) -> Self {
///         let turn = RepeatingMotion::new("Spinner", Duration::from_secs(1), ctx.rebuild_handle());
///         turn.run(true);
///         Self { turn }
///     }
///
///     // From `init_state` and `did_change_dependencies`.
///     fn follow(&mut self, ctx: &dyn LifecycleContext) {
///         self.turn.follow(&MotionScope::of(ctx));
///     }
/// }
/// ```
pub struct RepeatingMotion {
    run: Rc<Run>,
    /// The seat of the run's controller.
    driven: DrivenController,
    phase: Rc<dyn Animation<f64>>,
}

/// How a widget shows a motion that repeats, from [`RepeatingMotion::shown`].
#[expect(
    clippy::exhaustive_enums,
    reason = "a painter that leaves one out would show nothing for it"
)]
#[derive(Clone)]
pub enum RepeatingPhase {
    /// It stands still, in a picture of the widget's own choice.
    Still,
    /// The raster side moves it: its painter is called once.
    Track(RepeatTrack),
    /// The tree moves it: its painter paints anew as the phase moves.
    Animated(Rc<dyn Animation<f64>>),
}

impl RepeatingPhase {
    /// What a painter of it repaints by.
    #[must_use]
    pub fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        match self {
            Self::Animated(phase) => Some(Rc::clone(phase) as Rc<dyn Listenable>),
            Self::Still | Self::Track(_) => None,
        }
    }
}

impl PartialEq for RepeatingPhase {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Still, Self::Still) => true,
            (Self::Track(one), Self::Track(other)) => one == other,
            (Self::Animated(one), Self::Animated(other)) => Rc::ptr_eq(one, other),
            _ => false,
        }
    }
}

impl std::fmt::Debug for RepeatingPhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Still => f.write_str("Still"),
            Self::Track(track) => f.debug_tuple("Track").field(track).finish(),
            Self::Animated(phase) => f.debug_tuple("Animated").field(&phase.value()).finish(),
        }
    }
}

struct Run {
    controller: AnimationController,
    scope: RefCell<MotionScope>,
    period: Cell<Duration>,
    runs: Cell<bool>,
    /// When the raster side began to draw the motion, and how far into a round it was then; `None`
    /// while the controller runs it.
    zero: Cell<Option<(TrackTime, Duration)>>,
    rebuild: RebuildHandle,
    /// Tells of a change of the clock's pace on the registry followed.
    pace: RefCell<Option<Subscription>>,
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepeatingMotion")
            .field("period", &self.period.get())
            .field("runs", &self.runs.get())
            .field("zero", &self.zero.get())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for RepeatingMotion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.run.fmt(f)
    }
}

impl RepeatingMotion {
    /// A motion of `period` a round that stands at its start, named `label` in traces. `rebuild` is
    /// the handle of the state that owns it.
    ///
    /// # Panics
    ///
    /// For no period.
    #[must_use]
    pub fn new(label: &'static str, period: Duration, rebuild: RebuildHandle) -> Self {
        assert!(!period.is_zero(), "a motion that repeats takes time");
        let driven = AnimationController::builder(period)
            .debug_label(label)
            .build_on(None);
        let run = Run {
            controller: driven.controller().clone(),
            scope: RefCell::default(),
            period: Cell::new(period),
            runs: Cell::new(false),
            zero: Cell::new(None),
            rebuild,
            pace: RefCell::new(None),
        };
        Self {
            phase: Rc::new(run.controller.clone()),
            run: Rc::new(run),
            driven,
        }
    }

    /// Runs on `scope` from now on, at the phase shown.
    pub fn follow(&mut self, scope: &MotionScope) {
        let run = &self.run;
        let phase = run.phase();
        if let Err(error) = self.driven.rebind(scope.animation_registry()) {
            tracing::error!(%error, "a repeating motion lost its frame registry");
        }
        let pace = scope.animation_registry().map(|animation_registry| {
            let run = Rc::downgrade(run);
            animation_registry.listen_pace(Rc::new(move || Run::pace_changed(&run)))
        });
        drop(run.pace.replace(pace));
        drop(run.scope.replace(scope.clone()));
        run.sync(phase, false);
    }

    /// Runs the motion on from the phase shown, or holds it there. The next build shows it: called
    /// from `did_update_view`, or before a rebuild the caller asks for.
    pub fn run(&self, runs: bool) {
        if self.run.runs.get() != runs {
            let phase = self.run.phase();
            self.run.runs.set(runs);
            self.run.sync(phase, false);
        }
    }

    /// A round takes `period` from now on, and goes on from the phase shown, as the next build
    /// states it ([`run`](Self::run) says when to call).
    ///
    /// # Panics
    ///
    /// For no period.
    pub fn set_period(&self, period: Duration) {
        assert!(!period.is_zero(), "a motion that repeats takes time");
        let run = &self.run;
        if run.period.get() == period {
            return;
        }
        let phase = run.phase();
        run.period.set(period);
        run.controller.set_duration(period);
        // A running repeat keeps the period it started with.
        run.sync(phase, true);
    }

    /// How the motion shows at `ctx`: still where it does not [run](Self::run), nothing drives it, its
    /// ticker is off or motion is reduced.
    #[must_use]
    pub fn shown(&self, ctx: &dyn BuildContext) -> RepeatingPhase {
        let moves = self.run.runs.get()
            && self.is_driven()
            && TickerMode::is_enabled(ctx)
            && MediaQuery::motion_of(ctx) != Some(MotionPolicy::Reduce);
        if !moves {
            return RepeatingPhase::Still;
        }
        self.track().map_or_else(
            || RepeatingPhase::Animated(Rc::clone(&self.phase)),
            RepeatingPhase::Track,
        )
    }

    /// The motion as a track between `0.0` and `1.0`, where the raster side moves it.
    #[must_use]
    pub fn track(&self) -> Option<RepeatTrack> {
        let (start, into) = self.run.zero.get()?;
        let track = RepeatTrack::try_new(start, self.run.period.get(), 0.0, 1.0).ok()?;
        Some(track.advanced(into))
    }

    /// The phase, `0.0` to `1.0` once a round, as the tree moves it where there is no
    /// [`track`](Self::track): it stands still while there is one.
    #[must_use]
    pub const fn phase(&self) -> &Rc<dyn Animation<f64>> {
        &self.phase
    }

    /// Whether anything drives the motion: a registry of animations is there to run it on.
    #[must_use]
    pub fn is_driven(&self) -> bool {
        self.run.zero.get().is_some() || self.driven.is_bound()
    }

    /// Ends the motion for good and leaves the registry.
    pub fn dispose(&mut self) {
        drop(self.run.pace.take());
        self.run.zero.set(None);
        self.driven.dispose();
    }
}

impl Run {
    /// The phase shown now.
    fn phase(&self) -> f64 {
        let track = self.zero.get().zip(self.scope.borrow().now());
        track.map_or_else(
            || self.controller.value(),
            |((start, into), now)| {
                let passed = (now.saturating_duration_since(start) + into).as_nanos();
                let round = Duration::from_nanos_u128(passed % self.period.get().as_nanos());
                round.div_duration_f64(self.period.get())
            },
        )
    }

    fn pace_changed(run: &Weak<Self>) {
        let Some(run) = run.upgrade() else { return };
        let before = run.zero.get().is_some();
        let mut failure = FirstPanic::new();
        failure.contain(|| run.sync(run.phase(), false));
        if before != run.zero.get().is_some() {
            failure.contain(|| run.rebuild.schedule(RebuildReason::StateChange));
        }
        failure.resume();
    }

    /// Has the one that can run the motion now run it from `phase`: the raster side, or the
    /// controller. `anew` starts over a run that goes on by what no longer holds.
    ///
    /// Moving the controller tells those that listen to the phase: who runs the motion is settled
    /// before that, and one that fails keeps neither the hold nor the run from the motion.
    fn sync(&self, phase: f64, anew: bool) {
        let start = (self.runs.get() && self.raster_side_can_run())
            .then(|| self.scope.borrow().track_start())
            .flatten();
        let before = self.zero.get();
        if before.is_some() && start.is_some() && !anew {
            return;
        }
        self.zero.set(start.map(|now| {
            let into = self.period.get().mul_f64(phase.clamp(0.0, 1.0));
            (now, into)
        }));
        let mut failure = FirstPanic::new();
        if anew || before.is_some() || start.is_some() || !self.runs.get() {
            failure.contain(|| self.hold(phase));
        }
        // Read again: a listener may have stopped the motion or handed it over.
        if self.runs.get() && self.zero.get().is_none() && !self.controller.is_animating() {
            failure.contain(|| {
                if let Err(error) = self.controller.repeat(RepeatMode::Restart) {
                    tracing::warn!(%error, "a repeating motion could not run");
                }
            });
        }
        failure.resume();
    }

    /// Whether a track can hold a round of the period: one of centuries is the controller's.
    fn raster_side_can_run(&self) -> bool {
        RepeatTrack::try_new(TrackTime::REST, self.period.get(), 0.0, 1.0).is_ok()
    }

    /// Stands the controller at `phase`.
    fn hold(&self, phase: f64) {
        if let Err(error) = self.controller.set_value(phase) {
            tracing::warn!(%error, "a repeating motion could not be held");
        }
    }
}
