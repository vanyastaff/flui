//! [`LinearProgressIndicator`]: a Material 3 linear progress indicator.
//!
//! Determinate (`value: Some(fraction)`), it paints the fraction of its track
//! and runs no animation. Indeterminate (`None`), two bars sweep across the
//! track in a round of 1.75 s while motion is permitted: each bar's head and tail rests for that end's delay
//! (0, 250, 650 and 900 ms) and runs to the far end in 1000, 1000, 850 or 850 ms, eased
//! by Material 3's emphasized-accelerate curve (Compose `ProgressIndicator.kt`
//! constants). The motion is stated once and the raster side draws it (ADR-0606).

use std::any::Any;
use std::rc::Rc;
use std::time::Duration;

use flui_sdk::animation::Animation;
use flui_sdk::foundation::TextDirection;
use flui_sdk::foundation::{CreationSite, Listenable};
use flui_sdk::geometry::{Rect, Size};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{
    Canvas, CubicBezier, CustomPaintContext, CustomPainter, LineFigure, LineTrack, LitLine,
    LitPart, PhaseKeys, PhaseLeg, RepeatTrack, TrackError,
};
use flui_sdk::view::RebuildHandle;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    CustomPaint, Directionality, LocalizedLabel, MotionScope, RepeatingMotion, RepeatingPhase,
    WidgetsMessages,
};

use super::{Fraction, GAP, STOP, STROKE, paint_bar, paint_linear_track, progress_semantics};
use crate::theme::Theme;

/// One indeterminate cycle.
pub(super) const CYCLE: Duration = Duration::from_millis(1750);
/// The indicator's default size: Material 3's 240 × 4 dp.
pub(super) const WIDTH: f64 = 240.0;

/// `(delay, duration)` in milliseconds of each bar end's run across the
/// track: first bar head and tail, then second bar head and tail.
const BAR_ENDS: [(u64, u64); 4] = [(0, 1000), (250, 1000), (650, 850), (900, 850)];

/// The segment a still indeterminate indicator shows: centred, so it reads as activity and
/// never as a fraction done.
pub(super) const STILL_SPAN: (f64, f64) = (0.375, 0.625);

/// A Material 3 linear progress indicator.
///
/// With a [`value`](Self::value) it shows that fraction of the work as done:
/// the active bar, a 4 dp gap, the rest of the track, and a stop dot at the
/// track's end. Without one it is indeterminate and moves, drawn by the raster side: it goes on while the UI
/// thread is busy, and the tree makes no frame for it. It needs an ambient
/// [`AnimationRegistryScope`]. Without a bound scope, under a disabled
/// `TickerMode`, or with reduced motion, a static centered segment denotes
/// unknown-total work; it never denotes a percentage. Reduced motion parks the
/// repeating run without continuation frames. Needs a [`Theme`] ancestor for
/// its colors.
///
/// Under a right-to-left [`Directionality`] progress starts at the right
/// edge: the fill grows leftward and the indeterminate bars travel right to
/// left.
///
/// Assistive technology sees a progress bar with the percentage as its
/// value, or a loading spinner while indeterminate, labelled with
/// [`label`](Self::label).
///
/// # Examples
///
/// ```rust,ignore
/// LinearProgressIndicator::new().value(Some(0.4)).label("Upload");
/// ```
#[derive(Debug, Clone, StatefulView)]
pub struct LinearProgressIndicator {
    value: Option<f64>,
    label: LocalizedLabel,
    #[view(site)]
    site: CreationSite,
}

impl Default for LinearProgressIndicator {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl LinearProgressIndicator {
    /// An indeterminate indicator labelled "Loading".
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            value: None,
            label: WidgetsMessages::LOADING.into(),
            site: CreationSite::here(),
        }
    }

    /// The fraction of the work done, or `None` for an indeterminate
    /// indicator. The fraction is clamped into `[0, 1]`; a non-finite value
    /// keeps showing the last finite one (0 before the first).
    #[must_use]
    pub fn value(mut self, value: Option<f64>) -> Self {
        self.value = value;
        self
    }

    /// What assistive technology announces for the indicator.
    #[must_use]
    pub fn label(mut self, label: impl Into<LocalizedLabel>) -> Self {
        self.label = label.into();
        self
    }
}

/// Where the four bar ends of one indeterminate cycle are at each phase, as fractions of the track's width.
#[derive(Debug)]
pub(super) struct Bars {
    ends: [PhaseKeys; 4],
}

impl Bars {
    pub(super) fn new() -> Self {
        // Material 3 `emphasized accelerate` easing.
        let ease = CubicBezier::try_new(0.3, 0.0, 0.8, 0.15);
        let share = |millis: u64| Duration::from_millis(millis).div_duration_f64(CYCLE);
        let run = |(delay, duration)| {
            let end = PhaseLeg::to(share(delay + duration), 1.0, ease?);
            PhaseKeys::try_new(0.0, [PhaseLeg::rest(share(delay)), end])
        };
        Self {
            ends: BAR_ENDS.map(|end| {
                run(end).expect("BUG: every bar end's delay and run fit in the 1.75 s cycle")
            }),
        }
    }

    /// The two bars as `(tail, head)` fractions of the width at `t` through the cycle.
    pub(super) fn spans(&self, t: f64) -> [(f64, f64); 2] {
        let [head, tail, second_head, second_tail] =
            self.ends.each_ref().map(|end| end.value_at(t));
        [(tail, head), (second_tail, second_head)]
    }

    /// The same two bars as the lit parts of a line.
    fn parts(&self) -> [LitPart; 2] {
        let [head, tail, second_head, second_tail] = self.ends.clone();
        [
            LitPart::new(tail, head),
            LitPart::new(second_tail, second_head),
        ]
    }
}

/// Persistent state for [`LinearProgressIndicator`]. A determinate indicator
/// holds no animation: the round is made as the indicator becomes indeterminate and ends with that.
pub struct LinearProgressIndicatorState {
    /// Boxed, as a determinate indicator has none.
    sweep: Option<Box<Sweep>>,
    scope: MotionScope,
    rebuild: RebuildHandle,
    fraction: Fraction,
}

/// The indeterminate animation: the round, by the raster side or by the tree, and the bars read by it.
struct Sweep {
    round: RepeatingMotion,
    bars: Rc<Bars>,
}

impl std::fmt::Debug for LinearProgressIndicatorState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinearProgressIndicatorState")
            .field(
                "running",
                &(self.sweep.as_ref()).is_some_and(|sweep| sweep.round.is_driven()),
            )
            .finish_non_exhaustive()
    }
}

impl StatefulView for LinearProgressIndicator {
    type State = LinearProgressIndicatorState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let mut state = LinearProgressIndicatorState {
            sweep: None,
            scope: MotionScope::default(),
            rebuild: ctx.rebuild_handle(),
            fraction: Fraction::new(self.value),
        };
        state.run(self.value.is_none());
        state
    }
}

impl LinearProgressIndicatorState {
    /// Sweeps from the start of a cycle where `indeterminate` and it does not yet; ends the sweep otherwise.
    fn run(&mut self, indeterminate: bool) {
        if !indeterminate {
            if let Some(mut sweep) = self.sweep.take() {
                sweep.round.dispose();
            }
        } else if self.sweep.is_none() {
            let mut round = RepeatingMotion::new("ProgressIndicator", CYCLE, self.rebuild.clone());
            round.follow(&self.scope);
            round.run(true);
            self.sweep = Some(Box::new(Sweep {
                round,
                bars: Rc::new(Bars::new()),
            }));
        }
    }
}

impl ViewState<LinearProgressIndicator> for LinearProgressIndicatorState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.scope = MotionScope::of(ctx);
        if let Some(sweep) = &mut self.sweep {
            sweep.round.follow(&self.scope);
        }
    }

    fn build(&self, view: &LinearProgressIndicator, ctx: &dyn BuildContext) -> impl IntoView {
        let colors = Theme::of(ctx).color_scheme;
        let fraction = view.value.map(|_| self.fraction.get());
        let painter = BarPainter {
            progress: match (fraction, &self.sweep) {
                (Some(fraction), _) => Progress::Determinate(fraction),
                (None, Some(sweep)) => match sweep.round.shown(ctx) {
                    RepeatingPhase::Track(round) => Progress::Drawn(round, Rc::clone(&sweep.bars)),
                    RepeatingPhase::Animated(phase) => {
                        Progress::Animated(phase, Rc::clone(&sweep.bars))
                    }
                    RepeatingPhase::Still => Progress::Still,
                },
                (None, None) => Progress::Still,
            },
            track: colors.secondary_container,
            bar: colors.primary,
            rtl: Directionality::maybe_of(ctx) == Some(TextDirection::Rtl),
        };
        progress_semantics(&view.label, fraction, ctx).child(
            CustomPaint::new()
                .size(Size::new(WIDTH, STROKE))
                .painter(painter),
        )
    }

    fn did_update_view(&mut self, _old: &LinearProgressIndicator, new: &LinearProgressIndicator) {
        self.fraction.update(new.value);
        self.run(new.value.is_none());
    }

    fn dispose(&mut self) {
        self.run(false);
    }
}

/// What the painter draws.
#[derive(Debug)]
enum Progress {
    /// A fixed fraction of the track.
    Determinate(f64),
    /// A centred segment, which conveys activity and suggests no percentage.
    Still,
    /// Two bars the raster side moves by the round.
    Drawn(RepeatTrack, Rc<Bars>),
    /// Two bars at the phase of the round, painted anew as it moves.
    Animated(Rc<dyn Animation<f64>>, Rc<Bars>),
}

#[derive(Debug)]
struct BarPainter {
    progress: Progress,
    track: Color,
    bar: Color,
    /// Progress runs from the right edge: the fill grows leftward and the
    /// indeterminate bars travel right to left.
    rtl: bool,
}

impl BarPainter {
    /// The track of an indicator of `size` lit in `parts`.
    fn line(&self, size: Size, parts: [LitPart; 2]) -> Result<LitLine, TrackError> {
        let (from, to) = if self.rtl {
            (size.width, 0.0)
        } else {
            (0.0, size.width)
        };
        let y = size.height / 2.0;
        let figure = LineFigure::Level { y, from, to };
        let line = LitLine::try_new(figure, STROKE.min(size.height), self.bar, parts)?;
        line.try_with_rest(self.track, GAP)
    }

    /// Draws a fixed `span` of the track lit, with the stop at its end where that is a fraction of the work.
    fn paint_span(&self, canvas: &mut Canvas, size: Size, span: (f64, f64), stop: Option<Color>) {
        paint_linear_track(
            canvas,
            size.width,
            size.height,
            &[span],
            stop,
            self.track,
            self.rtl,
        );
        let (from, to) = span;
        if to > from {
            let left = if self.rtl { 1.0 - to } else { from };
            let height = STROKE.min(size.height);
            let top = (size.height - height) / 2.0;
            let bar = Rect::from_ltwh(left * size.width, top, (to - from) * size.width, height);
            paint_bar(canvas, bar, self.bar);
        }
    }
}

impl CustomPainter for BarPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        if size.width <= 0.0 {
            return;
        }
        // The stop leaves a box lower than it is.
        let height = size.height.max(STOP);
        let bounds = Rect::from_ltwh(0.0, (size.height - height) / 2.0, size.width, height);
        match &self.progress {
            Progress::Determinate(fraction) => ctx.draw_within(bounds, |ctx| {
                self.paint_span(ctx.canvas(), size, (0.0, *fraction), Some(self.bar));
            }),
            Progress::Still => {
                ctx.draw_within(bounds, |ctx| {
                    self.paint_span(ctx.canvas(), size, STILL_SPAN, None);
                });
            }
            Progress::Drawn(round, bars) => {
                // A box of no height shows no line.
                if let Ok(line) = self.line(size, bars.parts()) {
                    ctx.draw_moving_line(&LineTrack::new(line, *round));
                }
            }
            Progress::Animated(phase, bars) => {
                if let Ok(line) = self.line(size, bars.parts()) {
                    ctx.draw_within(bounds, |ctx| line.paint_at(phase.value(), ctx.canvas()));
                }
            }
        }
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        let Some(old) = (old as &dyn Any).downcast_ref::<Self>() else {
            return true;
        };
        old.track != self.track
            || old.rtl != self.rtl
            || old.bar != self.bar
            || match (&old.progress, &self.progress) {
                (Progress::Determinate(a), Progress::Determinate(b)) => a != b,
                (Progress::Still, Progress::Still) => false,
                (Progress::Drawn(a, bars), Progress::Drawn(b, other)) => {
                    a != b || !Rc::ptr_eq(bars, other)
                }
                (Progress::Animated(a, bars), Progress::Animated(b, other)) => {
                    !Rc::ptr_eq(a, b) || !Rc::ptr_eq(bars, other)
                }
                _ => true,
            }
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        match &self.progress {
            Progress::Determinate(_) | Progress::Still | Progress::Drawn(..) => None,
            Progress::Animated(phase, _) => Some(Rc::clone(phase) as Rc<dyn Listenable>),
        }
    }
}
