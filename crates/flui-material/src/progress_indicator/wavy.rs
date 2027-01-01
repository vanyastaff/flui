//! [`LinearWavyProgressIndicator`] and [`CircularWavyProgressIndicator`]: the Material 3
//! Expressive progress indicators whose active indicator is a travelling wave.
//!
//! The wave moves one wavelength a second. Its amplitude eases to zero over 500 ms when a
//! determinate indicator is at most 10 % or at least 95 % done, so the wave never crowds the
//! ends, and back when it leaves those bands. The indeterminate motion is the plain
//! variant's: the linear bars, or the circular arc of
//! [`ActivityArc`].

use flui_sdk::foundation::{CreationSite, Subscription};
use std::f64::consts::TAU;
use std::rc::Rc;
use std::time::Duration;

use flui_sdk::animation::{
    Animation, AnimationController, AnimationRegistry, AnimationStatus, DrivenController,
    RepeatMode,
};
use flui_sdk::foundation::Listenable;
use flui_sdk::foundation::TextDirection;
use flui_sdk::geometry::{Point, Rect, Size};
use flui_sdk::painting::paint::{Paint, Path, StrokeCap};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{CustomPaintContext, CustomPainter};
use flui_sdk::view::environment::AnimationRegistryScope;
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    ActivityArc, CustomPaint, Directionality, LocalizedLabel, TickerMode, WidgetsMessages,
};

use super::circular::determinate_arcs;
use super::linear::{self, Bars, STILL_SPAN};
use super::{Fraction, STROKE, moves, paint_bar, paint_linear_track, progress_semantics};
use crate::theme::Theme;

/// The wave travels one wavelength in this time.
const WAVE_PERIOD: Duration = Duration::from_secs(1);
/// How long the amplitude takes to ease in or out.
const AMPLITUDE_TRANSITION: Duration = Duration::from_millis(500);
/// A determinate wave lies flat at or below this fraction, and at or above
/// [`FLAT_ABOVE`].
const FLAT_BELOW: f64 = 0.1;
const FLAT_ABOVE: f64 = 0.95;

/// The linear wave: 3 dp amplitude, 40 dp wavelength determinate and 20 dp indeterminate.
const LINEAR_AMPLITUDE: f64 = 3.0;
const LINEAR_WAVELENGTH: f64 = 40.0;
const LINEAR_INDETERMINATE_WAVELENGTH: f64 = 20.0;
/// The linear indicator's height: the stroke plus the wave either side of it.
const LINEAR_HEIGHT: f64 = STROKE + 2.0 * LINEAR_AMPLITUDE;

/// The circular indicator: 48 dp across, a 1.6 dp wave about 15 dp long, fitted so a whole
/// number of waves goes round the circle.
const CIRCULAR_SIDE: f64 = 48.0;
const CIRCULAR_AMPLITUDE: f64 = 1.6;
const CIRCULAR_WAVELENGTH: f64 = 15.0;

/// The most points one wave path takes: a 240 dp bar needs about 240, so only an indicator
/// stretched across a huge layout reaches it, and its path stays bounded.
const MAX_SAMPLES: usize = 4096;

/// How many segments a wave `length` pixels long is drawn with: about one a pixel, which keeps
/// the polyline within a hundredth of a pixel of the sine at these amplitudes and wavelengths,
/// at least one, and at most [`MAX_SAMPLES`].
fn samples(length: f64) -> usize {
    if length.is_finite() {
        // Saturating: a length past `usize::MAX` converts to `usize::MAX`, then clamps.
        (length.ceil() as usize).clamp(1, MAX_SAMPLES)
    } else {
        MAX_SAMPLES
    }
}

/// The amplitude a determinate indicator at `fraction` eases toward, or an indeterminate one
/// (`None`) holds, as a share of the full amplitude.
fn amplitude_target(fraction: Option<f64>) -> f64 {
    match fraction {
        Some(fraction) if fraction <= FLAT_BELOW || fraction >= FLAT_ABOVE => 0.0,
        _ => 1.0,
    }
}

/// A Material 3 Expressive linear progress indicator, 240 × 10 dp, whose active indicator is
/// a wave.
///
/// Determinate with a [`value`](Self::value), indeterminate without one, with the flat
/// indicator's track, 4 dp gap and stop dot. The wave is 3 dp high and 40 dp long (20 dp
/// indeterminate) and travels one wavelength a second; it lies flat at or below 10 % and at
/// or above 95 %, easing over 500 ms. With reduced motion it lies flat and still; without a
/// ticking scope or under a disabled `TickerMode` it stands still. Needs a [`Theme`]
/// ancestor for its colors; follows [`Directionality`] like the flat indicator.
#[derive(Debug, Clone, StatefulView)]
pub struct LinearWavyProgressIndicator {
    value: Option<f64>,
    label: LocalizedLabel,
    #[view(site)]
    site: CreationSite,
}

/// A Material 3 Expressive circular progress indicator, 48 dp across, whose active arc is a
/// wave.
///
/// Determinate with a [`value`](Self::value), indeterminate without one, with the flat
/// indicator's track and gaps. The wave is 1.6 dp high and about 15 dp long, fitted to a
/// whole number of waves round the circle, and travels one wavelength a second; it lies flat
/// at or below 10 % and at or above 95 %, easing over 500 ms. With reduced motion it lies flat
/// and still; without a ticking scope or under a disabled `TickerMode` it stands still. Needs
/// a [`Theme`] ancestor for its colors.
#[derive(Debug, Clone, StatefulView)]
pub struct CircularWavyProgressIndicator {
    value: Option<f64>,
    label: LocalizedLabel,
    #[view(site)]
    site: CreationSite,
}

macro_rules! wavy_builders {
    ($name:ident) => {
        impl Default for $name {
            #[track_caller]
            fn default() -> Self {
                Self::new()
            }
        }

        impl $name {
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

            /// The fraction of the work done, or `None` for an indeterminate indicator. The
            /// fraction is clamped into `[0, 1]`; a non-finite value keeps showing the last
            /// finite one (0 before the first).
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
    };
}

wavy_builders!(LinearWavyProgressIndicator);
wavy_builders!(CircularWavyProgressIndicator);

/// The motion behind a wavy indicator: the travelling wave, its amplitude, and the
/// indeterminate cycle, each registered with the ambient [`AnimationRegistry`] while it runs.
struct Waves {
    /// Repeats every [`WAVE_PERIOD`]: the wave's phase.
    phase: DrivenController,
    /// The amplitude as a share of the full one, easing between 0 and 1.
    amplitude: DrivenController,
    /// The indeterminate motion's cycle, running only while indeterminate.
    cycle: DrivenController,
    animation_registry: Option<AnimationRegistry>,
    moving: bool,
    reduced: bool,
    fraction: Fraction,
    indeterminate: bool,
    /// The amplitude last eased toward.
    target: f64,
    /// Stops the wave once a determinate amplitude has settled at zero: a flat wave needs no
    /// frames.
    _flat: Subscription,
}

impl std::fmt::Debug for Waves {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waves")
            .field("running", &self.phase.is_bound())
            .field("indeterminate", &self.indeterminate)
            .finish_non_exhaustive()
    }
}

impl Waves {
    fn new(cycle: Duration, value: Option<f64>) -> Self {
        let fraction = Fraction::new(value);
        let shown = value.map(|_| fraction.get());
        let target = amplitude_target(shown);
        let amplitude = AnimationController::builder(AMPLITUDE_TRANSITION)
            .debug_label("WavyProgressIndicator.amplitude")
            .build_on(None);
        let _ = amplitude.controller().set_value(target);
        let phase = AnimationController::builder(WAVE_PERIOD)
            .debug_label("WavyProgressIndicator.phase")
            .build_on(None);
        let wave = phase.controller().clone();
        let level = amplitude.controller().clone();
        let flat = amplitude.controller().listen_status(Rc::new(move |status| {
            let settled = matches!(
                status,
                AnimationStatus::ForwardSettled | AnimationStatus::ReverseSettled
            );
            if settled && level.value() == 0.0 {
                let _ = wave.stop();
            }
        }));
        Self {
            phase,
            amplitude,
            cycle: AnimationController::builder(cycle)
                .debug_label("WavyProgressIndicator.cycle")
                .build_on(None),
            animation_registry: None,
            moving: false,
            reduced: false,
            fraction,
            indeterminate: value.is_none(),
            target,
            _flat: flat,
        }
    }

    /// The fraction shown, or `None` while indeterminate.
    fn shown(&self) -> Option<f64> {
        (!self.indeterminate).then(|| self.fraction.get())
    }

    fn update(&mut self, value: Option<f64>) {
        if self.indeterminate && value.is_some() {
            let _ = self.cycle.controller().set_value(0.0);
        }
        self.fraction.update(value);
        self.indeterminate = value.is_none();
        self.run();
    }

    /// Registers what should run with the current registry: the wave while it is or will be
    /// visible, the cycle while indeterminate; and eases the amplitude toward the current
    /// target. A wave easing out keeps running until the amplitude settles at zero.
    fn run(&mut self) {
        let active_registry = self
            .moving
            .then_some(())
            .and(self.animation_registry.as_ref());
        for driven in [&mut self.phase, &mut self.amplitude] {
            if let Err(error) = driven.rebind(active_registry) {
                tracing::error!(%error, "wavy progress indicator lost its frame registry");
            }
        }
        if self.indeterminate && self.moving && active_registry.is_some() {
            if let Err(error) = self.cycle.rebind(active_registry) {
                tracing::error!(%error, "wavy progress indicator lost its frame registry");
            }
            if !self.cycle.controller().is_animating() {
                let _ = self.cycle.controller().repeat(RepeatMode::Restart);
            }
        } else {
            let _ = self.cycle.controller().stop();
            let _ = self.cycle.rebind(None);
        }
        let target = if self.reduced {
            0.0
        } else {
            amplitude_target(self.shown())
        };
        if target != self.target || !self.amplitude.is_bound() {
            self.target = target;
            if self.amplitude.is_bound() && !self.reduced {
                let _ = self.amplitude.controller().animate_to(target, None);
            } else {
                let _ = self.amplitude.controller().set_value(target);
            }
        }
        let flat = !self.moving
            || active_registry.is_none()
            || (target == 0.0
                && !self.amplitude.controller().is_animating()
                && self.amplitude.controller().value() == 0.0);
        if flat {
            let _ = self.phase.controller().stop();
        } else if !self.phase.controller().is_animating() {
            let _ = self.phase.controller().repeat(RepeatMode::Restart);
        }
    }

    fn bind(&mut self, ctx: &dyn LifecycleContext) {
        self.animation_registry = AnimationRegistryScope::maybe_of(ctx);
        self.reduced =
            MediaQuery::motion_of(ctx) == Some(flui_sdk::animation::MotionPolicy::Reduce);
        self.moving = !self.reduced && TickerMode::is_enabled(ctx);
        self.run();
    }

    /// What a painter samples: the moving controllers when the indicator may move, nothing
    /// (a still frame) when it may not, and a zero amplitude under reduced motion.
    fn sample(&self, ctx: &dyn BuildContext) -> WaveSample {
        let reduced = MediaQuery::motion_of(ctx) == Some(flui_sdk::animation::MotionPolicy::Reduce);
        let moving = self.phase.is_bound() && moves(ctx);
        WaveSample {
            phase: moving.then(|| self.phase.controller().clone()),
            amplitude: (!reduced).then(|| self.amplitude.controller().clone()),
            cycle: (moving && self.indeterminate).then(|| self.cycle.controller().clone()),
            fraction: self.shown(),
        }
    }

    fn dispose(&mut self) {
        for driven in [&mut self.phase, &mut self.amplitude, &mut self.cycle] {
            let _ = driven.controller().stop();
            let _ = driven.rebind(None);
            driven.dispose();
        }
    }
}

/// The controllers a painter reads at paint time.
#[derive(Debug)]
struct WaveSample {
    /// The wave's phase, or `None` for a still wave.
    phase: Option<AnimationController>,
    /// The amplitude share, or `None` for a flat wave.
    amplitude: Option<AnimationController>,
    /// The indeterminate cycle, or `None` for a still indeterminate frame.
    cycle: Option<AnimationController>,
    /// The determinate fraction, or `None` while indeterminate.
    fraction: Option<f64>,
}

impl WaveSample {
    fn phase(&self) -> f64 {
        self.phase.as_ref().map_or(0.0, Animation::value)
    }

    fn amplitude(&self) -> f64 {
        self.amplitude.as_ref().map_or(0.0, Animation::value)
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        // The phase runs whenever the indicator moves and ticks with the other controllers,
        // so following it repaints every moving frame.
        self.phase
            .as_ref()
            .map(|controller| Rc::new(controller.clone()) as Rc<dyn Listenable>)
    }
}

/// Persistent state for [`LinearWavyProgressIndicator`].
#[derive(Debug)]
pub struct LinearWavyProgressIndicatorState {
    waves: Waves,
    bars: Rc<Bars>,
}

/// Persistent state for [`CircularWavyProgressIndicator`].
#[derive(Debug)]
pub struct CircularWavyProgressIndicatorState {
    waves: Waves,
    arc: Rc<ActivityArc>,
}

impl StatefulView for LinearWavyProgressIndicator {
    type State = LinearWavyProgressIndicatorState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        LinearWavyProgressIndicatorState {
            waves: Waves::new(linear::CYCLE, self.value),
            bars: Rc::new(Bars::new()),
        }
    }
}

impl StatefulView for CircularWavyProgressIndicator {
    type State = CircularWavyProgressIndicatorState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        CircularWavyProgressIndicatorState {
            waves: Waves::new(ActivityArc::CYCLE, self.value),
            arc: Rc::new(ActivityArc::new()),
        }
    }
}

impl ViewState<LinearWavyProgressIndicator> for LinearWavyProgressIndicatorState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.waves.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.waves.bind(ctx);
    }

    fn build(&self, view: &LinearWavyProgressIndicator, ctx: &dyn BuildContext) -> impl IntoView {
        let colors = Theme::of(ctx).color_scheme;
        let sample = self.waves.sample(ctx);
        let fraction = sample.fraction;
        let painter = LinearWavePainter {
            sample,
            bars: Rc::clone(&self.bars),
            active: colors.primary,
            track: colors.secondary_container,
            rtl: Directionality::maybe_of(ctx) == Some(TextDirection::Rtl),
        };
        progress_semantics(&view.label, fraction, ctx).child(
            CustomPaint::new()
                .size(Size::new(linear::WIDTH, LINEAR_HEIGHT))
                .painter(painter),
        )
    }

    fn did_update_view(
        &mut self,
        _old: &LinearWavyProgressIndicator,
        new: &LinearWavyProgressIndicator,
    ) {
        self.waves.update(new.value);
    }

    fn dispose(&mut self) {
        self.waves.dispose();
    }
}

impl ViewState<CircularWavyProgressIndicator> for CircularWavyProgressIndicatorState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.waves.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.waves.bind(ctx);
    }

    fn build(&self, view: &CircularWavyProgressIndicator, ctx: &dyn BuildContext) -> impl IntoView {
        let colors = Theme::of(ctx).color_scheme;
        let sample = self.waves.sample(ctx);
        let fraction = sample.fraction;
        let painter = CircularWavePainter {
            sample,
            arc: Rc::clone(&self.arc),
            active: colors.primary,
            track: colors.secondary_container,
        };
        progress_semantics(&view.label, fraction, ctx).child(
            CustomPaint::new()
                .size(Size::new(CIRCULAR_SIDE, CIRCULAR_SIDE))
                .painter(painter),
        )
    }

    fn did_update_view(
        &mut self,
        _old: &CircularWavyProgressIndicator,
        new: &CircularWavyProgressIndicator,
    ) {
        self.waves.update(new.value);
    }

    fn dispose(&mut self) {
        self.waves.dispose();
    }
}

/// Paints a linear wavy indicator: the flat track, gaps and stop dot, and a wave over each
/// active span.
#[derive(Debug)]
struct LinearWavePainter {
    sample: WaveSample,
    bars: Rc<Bars>,
    active: Color,
    track: Color,
    rtl: bool,
}

impl CustomPainter for LinearWavePainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        let (width, height) = (size.width, size.height);
        if !width.is_finite() || !height.is_finite() || width <= 0.0 {
            return;
        }
        let mut buf = [(0.0, 0.0); 2];
        let (len, stop, wavelength) = match (self.sample.fraction, &self.sample.cycle) {
            (Some(fraction), _) => {
                buf[0] = (0.0, fraction);
                (1, Some(self.active), LINEAR_WAVELENGTH)
            }
            (None, Some(cycle)) => {
                buf = self.bars.spans(cycle.value());
                (2, None, LINEAR_INDETERMINATE_WAVELENGTH)
            }
            (None, None) => {
                buf[0] = STILL_SPAN;
                (1, None, LINEAR_INDETERMINATE_WAVELENGTH)
            }
        };
        let spans = &buf[..len];
        paint_linear_track(canvas, width, height, spans, stop, self.track, self.rtl);
        let amplitude = LINEAR_AMPLITUDE.min(height / 2.0) * self.sample.amplitude();
        let phase = self.sample.phase();
        let paint = Paint::stroke(self.active, STROKE).with_stroke_cap(StrokeCap::Round);
        let wave = |x: f64| height / 2.0 + amplitude * (TAU * (x / wavelength - phase)).sin();
        for &(from, to) in spans {
            if to <= from {
                continue;
            }
            let (from, to) = (from * width, to * width);
            if to - from <= STROKE {
                let left = if self.rtl { width - to } else { from };
                let top = wave(f64::midpoint(from, to)) - STROKE / 2.0;
                let bar = Rect::from_ltwh(left, top, to - from, STROKE);
                paint_bar(canvas, bar, self.active);
                continue;
            }
            // The round ends of the stroke lie within the span.
            let (from, to) = (from + STROKE / 2.0, to - STROKE / 2.0);
            let steps = samples(to - from);
            let mut path = Path::new();
            for i in 0..=steps {
                let x = from + (to - from) * (i as f64 / steps as f64);
                let point = Point::new(if self.rtl { width - x } else { x }, wave(x));
                if i == 0 {
                    path.move_to(point);
                } else {
                    path.line_to(point);
                }
            }
            canvas.draw_path(&path, &paint);
        }
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        true
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        self.sample.repaint()
    }
}

/// Paints a circular wavy indicator: for a determinate one the flat track with its gaps and a
/// wavy active arc, for an indeterminate one the wavy arc of the indeterminate motion.
#[derive(Debug)]
struct CircularWavePainter {
    sample: WaveSample,
    arc: Rc<ActivityArc>,
    active: Color,
    track: Color,
}

impl CustomPainter for CircularWavePainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        let side = size.width.min(size.height);
        if !side.is_finite() || side <= STROKE + 2.0 * CIRCULAR_AMPLITUDE {
            return;
        }
        let center = Point::new(size.width / 2.0, size.height / 2.0);
        let radius = (side - STROKE) / 2.0 - CIRCULAR_AMPLITUDE;
        let stroke = |color| Paint::stroke(color, STROKE).with_stroke_cap(StrokeCap::Round);
        let (start, sweep) = match (self.sample.fraction, &self.sample.cycle) {
            (Some(fraction), _) => {
                let [active, (track_start, track_sweep)] = determinate_arcs(fraction, radius);
                if track_sweep > 0.0 {
                    let rect = Rect::from_ltwh(
                        center.x - radius,
                        center.y - radius,
                        2.0 * radius,
                        2.0 * radius,
                    );
                    canvas.draw_arc(rect, track_start, track_sweep, false, &stroke(self.track));
                }
                active
            }
            (None, Some(cycle)) => self.arc.at(cycle.value()),
            (None, None) => self.arc.at(0.0),
        };
        if sweep <= 0.0 {
            return;
        }
        // A whole number of waves round the circle, so the wave is continuous where it meets
        // itself and travels without a seam.
        // Divided before multiplied, so a huge radius cannot overflow the count.
        let waves = (radius / CIRCULAR_WAVELENGTH * TAU).round().max(1.0);
        let amplitude = CIRCULAR_AMPLITUDE * self.sample.amplitude();
        let phase = self.sample.phase();
        let steps = samples(sweep * radius);
        let mut path = Path::new();
        for i in 0..=steps {
            let angle = start + sweep * (i as f64 / steps as f64);
            // On a circle too large for the wave's phase to stay finite, the arc lies flat.
            let wave = waves * angle - TAU * phase;
            let r = if wave.is_finite() {
                radius + amplitude * wave.sin()
            } else {
                radius
            };
            let point = Point::new(center.x + r * angle.cos(), center.y + r * angle.sin());
            if i == 0 {
                path.move_to(point);
            } else {
                path.line_to(point);
            }
        }
        canvas.draw_path(&path, &stroke(self.active));
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        true
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        self.sample.repaint()
    }
}
