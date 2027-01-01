//! An indeterminate circular activity indicator.

use std::any::Any;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Point, Size};
use flui_foundation::{CreationSite, Listenable};
use flui_layer::{
    CubicBezier, LineFigure, LineTrack, LitLine, LitPart, PhaseKeys, PhaseLeg, TrackError,
};
use flui_painting::styling::Color;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_semantics::SemanticsRole;
use flui_view::prelude::*;

use crate::{
    CustomPaint, LocalizedLabel, MotionScope, RepaintBoundary, RepeatingMotion, RepeatingPhase,
    Semantics, WidgetsMessages,
};

/// One cycle of the indicator's motion.
const CYCLE: Duration = Duration::from_secs(6);
/// The indicator's side, in logical pixels.
const SIDE: f64 = 40.0;
/// The arc's stroke width, in logical pixels.
const STROKE: f64 = 4.0;
/// The arc's length as a fraction of the circle, at rest and at full sweep.
const MIN_SWEEP: f64 = 0.1;
const MAX_SWEEP: f64 = 0.87;
/// The whole arc turns this often, evenly, every cycle.
const TURNS: f64 = 3.0;
/// Four extra quarter turns per cycle: each takes this share of its quarter of the cycle, 300 ms, and
/// rests for the other.
const JERK: f64 = 0.2;

/// Material 3 easing: `standard` and `emphasized decelerate`, by their control points.
const STANDARD: [f64; 4] = [0.2, 0.0, 0.0, 1.0];
const EMPHASIZED_DECELERATE: [f64; 4] = [0.05, 0.7, 0.1, 1.0];

const DEFAULT_COLOR: Color = Color::rgb(38, 102, 192);

/// An indeterminate circular activity indicator: an arc that grows, shrinks
/// and turns, repeating every six seconds.
///
/// The motion, after Material 3's indeterminate circular indicator, is a turn of three rounds a cycle
/// with four eased quarter turns on top, and a sweep from 10 % to 87 % of the circle and back. It is
/// stated once ([`RepeatingMotion`]): the raster side draws every frame of it, so the arc goes on while the
/// UI thread is busy and the tree makes no frame for it. Under a clock slowed or paused, or with no UI
/// runtime, the arc is painted anew each frame. Its repaint boundary keeps that to its own region.
///
/// Without an ambient [`AnimationRegistryScope`], under a disabled
/// [`TickerMode`](crate::TickerMode) or with reduced motion the indicator paints a visible static arc. It is
/// exposed to assistive technology as a
/// [`SemanticsRole::ProgressBar`] with its [`label`](Self::label).
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_widgets::ActivityIndicator;
/// let _ = ActivityIndicator::new().label("Loading messages");
/// ```
#[derive(Debug, Clone, StatefulView)]
pub struct ActivityIndicator {
    color: Color,
    label: LocalizedLabel,
    #[view(site)]
    site: CreationSite,
}

impl Default for ActivityIndicator {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl ActivityIndicator {
    /// An indicator in the default color, labelled "Loading".
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            color: DEFAULT_COLOR,
            label: WidgetsMessages::LOADING.into(),
            site: CreationSite::here(),
        }
    }

    /// The arc's color.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// What assistive technology announces for the indicator.
    #[must_use]
    pub fn label(mut self, label: impl Into<LocalizedLabel>) -> Self {
        self.label = label.into();
        self
    }
}

/// The motion of an indeterminate circular indicator: the arc to draw at each
/// point of a six-second cycle.
///
/// A turn, the even one with the four eased quarter turns on top, and a sweep from 10 % to 87 % of the circle
/// and back, after Material 3's indeterminate circular indicator. [`ActivityIndicator`] draws it; a design
/// system's own indicator that draws the arc differently (a wavy one, say) samples the same motion rather
/// than keeping a copy.
#[derive(Debug)]
pub struct ActivityArc {
    /// Where the arc starts, in rounds from 12 o'clock.
    turn: PhaseKeys,
    /// The arc's length as a fraction of the circle.
    sweep: PhaseKeys,
}

impl Default for ActivityArc {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl ActivityArc {
    /// One cycle of the motion.
    pub const CYCLE: Duration = CYCLE;

    /// The arc at `progress` through a cycle, in `[0, 1]`: its start angle and its sweep, in
    /// radians, clockwise from the positive x axis on a y-down canvas (so a start of `−π/2`
    /// is 12 o'clock). Both are finite for every finite `progress`.
    #[must_use]
    pub fn at(&self, progress: f64) -> (f64, f64) {
        let start = self.turn.value_at(progress).rem_euclid(1.0) * TAU - FRAC_PI_2;
        (start, self.sweep.value_at(progress) * TAU)
    }

    /// The motion.
    #[must_use]
    pub fn new() -> Self {
        Self::keys().expect("BUG: the constants are finite and in order")
    }

    fn keys() -> Result<Self, TrackError> {
        let ease = |[x1, y1, x2, y2]: [f64; 4]| CubicBezier::try_new(x1, y1, x2, y2);
        let (standard, decelerate) = (ease(STANDARD)?, ease(EMPHASIZED_DECELERATE)?);
        let quarters = [0.0, 0.25, 0.5, 0.75].into_iter().flat_map(|quarter| {
            let end = quarter + 0.25;
            let jerk = PhaseLeg::to(quarter + JERK * 0.25, end, decelerate);
            [jerk, PhaseLeg::rest(end)]
        });
        Ok(Self {
            turn: PhaseKeys::try_new(0.0, quarters)?.try_with_even(TURNS)?,
            sweep: PhaseKeys::try_new(
                MIN_SWEEP,
                [
                    PhaseLeg::to(0.5, MAX_SWEEP, standard),
                    PhaseLeg::to(1.0, MIN_SWEEP, standard),
                ],
            )?,
        })
    }

    /// The arc as a line lit in one part of the circle of `radius` about `center`, `None` where there is no
    /// such circle.
    fn line(&self, center: Point, radius: f64, color: Color) -> Option<LitLine> {
        let figure = LineFigure::Circle {
            center,
            radius,
            angle: -FRAC_PI_2,
        };
        let part = LitPart::new(PhaseKeys::try_constant(0.0).ok()?, self.sweep.clone());
        let line = LitLine::try_new(figure, STROKE, color, [part]).ok()?;
        Some(line.shifted(self.turn.clone()))
    }
}

/// Persistent state for [`ActivityIndicator`]: the round, by the raster side or by the tree, and the motion
/// read by it.
#[derive(Debug)]
pub struct ActivityIndicatorState {
    round: RepeatingMotion,
    motion: Rc<ActivityArc>,
}

impl StatefulView for ActivityIndicator {
    type State = ActivityIndicatorState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let round = RepeatingMotion::new("ActivityIndicator", CYCLE, ctx.rebuild_handle());
        round.run(true);
        ActivityIndicatorState {
            round,
            motion: Rc::new(ActivityArc::new()),
        }
    }
}

impl ViewState<ActivityIndicator> for ActivityIndicatorState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.round.follow(&MotionScope::of(ctx));
    }

    fn build(&self, view: &ActivityIndicator, ctx: &dyn BuildContext) -> impl IntoView {
        let painter = ArcPainter {
            round: self.round.shown(ctx),
            motion: Rc::clone(&self.motion),
            color: view.color,
        };
        Semantics::new()
            .role(SemanticsRole::ProgressBar)
            .label(view.label.resolve(ctx))
            .child(
                RepaintBoundary::new().child(
                    CustomPaint::new()
                        .size(Size::new(SIDE, SIDE))
                        .painter(painter),
                ),
            )
    }

    fn dispose(&mut self) {
        self.round.dispose();
    }
}

/// Paints the arc, or states its motion.
#[derive(Debug)]
struct ArcPainter {
    round: RepeatingPhase,
    motion: Rc<ActivityArc>,
    color: Color,
}

impl CustomPainter for ArcPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let side = size.width.min(size.height);
        let center = Point::new(size.width / 2.0, size.height / 2.0);
        let radius = (side - STROKE) / 2.0;
        let Some(line) = self.motion.line(center, radius, self.color) else {
            return;
        };
        match &self.round {
            RepeatingPhase::Track(round) => ctx.draw_moving_line(&LineTrack::new(line, *round)),
            RepeatingPhase::Animated(phase) => line.paint_at(phase.value(), ctx.canvas()),
            RepeatingPhase::Still => line.paint_at(0.0, ctx.canvas()),
        }
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>().is_none_or(|old| {
            old.color != self.color
                || old.round != self.round
                || !Rc::ptr_eq(&old.motion, &self.motion)
        })
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        self.round.repaint()
    }
}
