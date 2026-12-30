//! [`RepeatingDecoratedBox`]: a decoration that goes between two without end.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animatable, Animation, ConstantAnimation, MotionPolicy};
use flui_foundation::CreationSite;
use flui_layer::{DecorationTrack, RepeatTrack, TrackTime};
use flui_objects::DecorationPosition;
use flui_painting::styling::BoxDecoration;
use flui_view::environment::MediaQuery;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, ViewState};

use crate::animated::animated_decorated_box::MovingDecorationView;
use crate::{MotionScope, RepeatingMotion, TickerMode};

/// Paints behind its child a [`BoxDecoration`] that goes from one to another in each period, for as
/// long as it is shown: a ring of colors that turns, a band of light that runs along a button.
///
/// Each round starts at the first decoration anew. Where both look the same the motion has no jump: a
/// sweep a whole turn further, a repeated gradient a whole tile further. Any other two go
/// [`there_and_back`](Self::there_and_back), as a glow does that breathes. What is between two
/// decorations is what [`BoxDecoration::lerp`] makes of them.
///
/// While the frame clock runs at its own rate the motion is stated once ([`DecorationTrack`]): the
/// raster side draws every frame of it and the tree may sleep. Under a clock slowed or paused the tree
/// moves the decoration. Under reduced motion, under a [`TickerMode`] that is off, and with nothing to
/// drive it, the box shows the first decoration.
///
/// ```
/// use std::f64::consts::TAU;
/// use std::time::Duration;
///
/// use flui_painting::styling::{BoxDecoration, Color, Gradient, SweepGradient};
/// use flui_widgets::{RepeatingDecoratedBox, SizedBox};
///
/// let ring = |turned: f64| {
///     let colors = [Color::RED, Color::GREEN, Color::BLUE, Color::RED];
///     let sweep = SweepGradient::centered(colors).angles(turned, turned + TAU);
///     BoxDecoration::with_gradient(Gradient::Sweep(sweep))
/// };
/// let halo = RepeatingDecoratedBox::new(ring(0.0), ring(TAU), Duration::from_secs(3))
///     .child(SizedBox::new(96.0, 96.0));
/// # let _ = halo;
/// ```
#[derive(Clone, StatefulView)]
pub struct RepeatingDecoratedBox {
    from: BoxDecoration,
    to: BoxDecoration,
    period: Duration,
    returns: bool,
    position: DecorationPosition,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl RepeatingDecoratedBox {
    /// Goes evenly from `from` to `to` in each `period`, and begins again.
    ///
    /// # Panics
    ///
    /// For a period of nothing or of more than the 584 years a clock counts.
    #[track_caller]
    pub fn new(from: BoxDecoration, to: BoxDecoration, period: Duration) -> Self {
        assert!(
            !period.is_zero() && u64::try_from(period.as_nanos()).is_ok(),
            "a round takes a time that a clock counts: {period:?}",
        );
        Self {
            from,
            to,
            period,
            returns: false,
            position: DecorationPosition::Background,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Goes to the other decoration and back in each period, slowest at both.
    #[must_use]
    pub const fn there_and_back(mut self) -> Self {
        self.returns = true;
        self
    }

    /// Paints the decoration over the child instead of behind it.
    #[must_use]
    pub const fn foreground(mut self) -> Self {
        self.position = DecorationPosition::Foreground;
        self
    }

    /// Sets the decorated child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    fn track(&self, rounds: RepeatTrack) -> DecorationTrack {
        let (from, to) = (self.from.clone(), self.to.clone());
        if self.returns {
            DecorationTrack::swaying(from, to, rounds)
        } else {
            DecorationTrack::repeating(from, to, rounds)
        }
    }
}

impl std::fmt::Debug for RepeatingDecoratedBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepeatingDecoratedBox")
            .field("from", &self.from)
            .field("to", &self.to)
            .field("period", &self.period)
            .field("returns", &self.returns)
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

/// The rounds.
#[derive(Debug)]
pub struct RepeatingDecoratedBoxState {
    rounds: RepeatingMotion,
}

impl StatefulView for RepeatingDecoratedBox {
    type State = RepeatingDecoratedBoxState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let rebuild = ctx.rebuild_handle();
        let rounds = RepeatingMotion::new("RepeatingDecoratedBox", self.period, rebuild);
        rounds.run(true);
        RepeatingDecoratedBoxState { rounds }
    }
}

impl ViewState<RepeatingDecoratedBox> for RepeatingDecoratedBoxState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.rounds.follow(&MotionScope::of(ctx));
    }

    fn build(&self, view: &RepeatingDecoratedBox, ctx: &dyn BuildContext) -> impl IntoView {
        let moves = self.rounds.is_driven()
            && TickerMode::is_enabled(ctx)
            && MediaQuery::motion_of(ctx) != Some(MotionPolicy::Reduce);
        let track = self.rounds.track().filter(|_| moves);
        let source: Rc<dyn Animation<BoxDecoration>> = if moves && track.is_none() {
            Rc::new(Rounds::of(view).animate(Rc::clone(self.rounds.phase())))
        } else {
            Rc::new(ConstantAnimation::new(view.from.clone()))
        };
        // One view whatever moves it, so the child keeps its state as the clock changes pace.
        MovingDecorationView {
            source,
            track: track.map(|rounds| view.track(rounds)),
            position: view.position,
            child: view.child.clone(),
        }
    }

    fn did_update_view(&mut self, _old: &RepeatingDecoratedBox, new: &RepeatingDecoratedBox) {
        self.rounds.set_period(new.period);
    }

    fn dispose(&mut self) {
        self.rounds.dispose();
    }
}

/// The decoration of a box at a phase of its rounds: a track whose round takes a second.
struct Rounds(DecorationTrack);

impl Rounds {
    fn of(view: &RepeatingDecoratedBox) -> Self {
        let round = RepeatTrack::try_new(TrackTime::ZERO, Duration::from_secs(1), 0.0, 1.0)
            .expect("BUG: a second is a period");
        Self(view.track(round))
    }
}

impl Animatable for Rounds {
    type Value = BoxDecoration;

    fn transform(&self, phase: f64) -> BoxDecoration {
        let passed = Duration::try_from_secs_f64(phase).unwrap_or_default();
        self.0.decoration_at(TrackTime::ZERO.saturating_add(passed))
    }
}
