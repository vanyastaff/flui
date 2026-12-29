//! A motion that repeats for as long as its widget shows it, moved by the raster side where it can
//! be.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_animation::{Animation, AnimationController, DrivenController, RepeatMode};
use flui_foundation::Subscription;
use flui_layer::{RepeatTrack, TrackTime};
use flui_view::{RebuildHandle, RebuildReason};

use super::color_motion::MotionScope;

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
/// - in `build` hands its painter the [`track`](Self::track), or the
///   [`phase`](Self::phase) to repaint by where there is none.
///
/// Under a [`TickerMode`](crate::TickerMode) that is off and reduced motion a widget shows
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
        if let Err(error) = self.driven.rebind(scope.vsync()) {
            tracing::error!(%error, "a repeating motion lost its frame registry");
        }
        let pace = scope.vsync().map(|vsync| {
            let run = Rc::downgrade(run);
            vsync.listen_pace(Rc::new(move || Run::pace_changed(&run)))
        });
        drop(run.pace.replace(pace));
        drop(run.scope.replace(scope.clone()));
        let _ = run.sync(phase);
    }

    /// Runs the motion on from the phase shown, or holds it there. The next build shows it: called
    /// from `did_update_view`, or before a rebuild the caller asks for.
    pub fn run(&self, runs: bool) {
        if self.run.runs.get() != runs {
            let phase = self.run.phase();
            self.run.runs.set(runs);
            let _ = self.run.sync(phase);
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
        run.zero.set(None);
        // A running repeat keeps the period it started with.
        run.hold(phase);
        let _ = run.sync(phase);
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
        if let Some(run) = run.upgrade()
            && run.sync(run.phase())
        {
            run.rebuild.schedule(RebuildReason::StateChange);
        }
    }

    /// Has the one that can run the motion now run it from `phase`: the raster side, or the
    /// controller. Answers whether that changed.
    fn sync(&self, phase: f64) -> bool {
        let start = (self.runs.get())
            .then(|| self.scope.borrow().track_start())
            .flatten();
        let before = self.zero.get();
        match (before, start) {
            (Some(_), Some(_)) => {}
            (None, Some(now)) => {
                self.hold(phase);
                let into = self.period.get().mul_f64(phase.clamp(0.0, 1.0));
                self.zero.set(Some((now, into)));
            }
            (_, None) => {
                self.zero.set(None);
                if before.is_some() || !self.runs.get() {
                    self.hold(phase);
                }
                if self.runs.get() && !self.controller.is_animating() {
                    let run = self.controller.repeat(RepeatMode::Restart);
                    if let Err(error) = run {
                        tracing::warn!(%error, "a repeating motion could not run");
                    }
                }
            }
        }
        before.is_some() != self.zero.get().is_some()
    }

    /// Stands the controller at `phase`.
    fn hold(&self, phase: f64) {
        if let Err(error) = self.controller.set_value(phase) {
            tracing::warn!(%error, "a repeating motion could not be held");
        }
    }
}
