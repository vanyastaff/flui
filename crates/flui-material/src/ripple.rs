//! Material 3 press feedback: the state layer and the ripple an [`InkWell`](crate::InkWell)
//! paints under its child.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_sdk::animation::{
    Animation, AnimationController, AnimationStatus, Curve, DrivenController, MotionSpec, Vsync,
    curves,
};
use flui_sdk::foundation::{ChangeNotifier, CreationSite, Listenable, Subscription};
use flui_sdk::geometry::{Point, RRect, Size};
use flui_sdk::painting::paint::{Clip, ClipOp, Paint};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{
    CubicBezier, CubicBezierTrack, CustomPaintContext, CustomPainter, InkMotion, TrackError,
    TrackTime, TransformTrack,
};
use flui_sdk::scheduler::{AsyncDriver, TaskToken, TimerHandle};
use flui_sdk::view::prelude::*;
use flui_sdk::view::{BoxedView, InheritedView, RebuildHandle, impl_inherited_view};
use flui_sdk::widgets::{
    ColorMotion, MotionScope, WidgetState, WidgetStateProperty, WidgetStates,
    WidgetStatesController,
};

use crate::shape::MaterialShape;

/// The state layer's alpha per interaction state, applied to the ripple
/// colour's own alpha.
///
/// When several states hold at once, the strongest wins: dragged, then
/// pressed, then focused, then hovered.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StateLayerAlpha {
    /// While a pointer hovers the surface.
    pub hovered: f64,
    /// While the surface has keyboard focus.
    pub focused: f64,
    /// While the surface is pressed; also the ripple's alpha.
    pub pressed: f64,
    /// While the surface is dragged.
    pub dragged: f64,
}

impl StateLayerAlpha {
    /// The Material 3 state-layer opacity tokens.
    pub const M3: Self = Self {
        hovered: 0.08,
        focused: 0.10,
        pressed: 0.10,
        dragged: 0.16,
    };

    /// The alpha for `states`: the strongest active interaction state's, or 0
    /// when none is active.
    #[must_use]
    pub fn resolve(&self, states: WidgetStates) -> f64 {
        if states.contains_state(WidgetState::Dragged) {
            self.dragged
        } else if states.contains_state(WidgetState::Pressed) {
            self.pressed
        } else if states.contains_state(WidgetState::FocusVisible) {
            self.focused
        } else if states.contains_state(WidgetState::Hovered) {
            self.hovered
        } else {
            0.0
        }
    }
}

impl Default for StateLayerAlpha {
    fn default() -> Self {
        Self::M3
    }
}

/// How the [`InkWell`](crate::InkWell)s below a [`RippleScope`] show
/// interaction.
///
/// `color` is the ripple and state-layer colour. A well's own
/// [`overlay_color`](crate::InkWell::overlay_color) wins over it; without
/// either, the well uses its [`Theme`](crate::Theme)'s `on_surface`, and
/// without a theme it paints no feedback.
///
///
/// An `InkWell` owns its feedback (an *indication*, in Compose's terms):
/// nothing is registered on an ancestor `Material`, so a ripple can never
/// paint outside the well that started it. The indication has two parts:
///
/// - **State layer.** One fill of the well's shape whose alpha follows the
///   interaction states through [`StateLayerAlpha`]: hover 0.08, focus 0.10,
///   pressed 0.10, dragged 0.16. Entering hover takes 15 ms, entering focus or
///   a drag 45 ms, and leaving any state 150 ms, all linear. The raster side
///   draws the frames between ([`ColorMotion`]). Its motion
///   exists only while the layer shows or moves: it starts at the first
///   visible target and goes once the well is back at rest (Flutter's
///   `InkWell` makes its `InkHighlight` on the first state that shows one),
///   so a resting well holds no controller and no frame registration.
/// - **Ripple.** A short queue of waves. Each wave starts at the pointer-down
///   position with radius `0.3 × max(width, height)` and grows over 225 ms
///   (fast-out-slow-in) to the distance from its origin to the farthest corner
///   plus 10 dp. It fades in over 75 ms; once released it fades out over
///   150 ms, but a release before the fade-in completes waits for it, so a
///   quick tap still shows the full press alpha. A cancelled contact fades out
///   at once from where its fade-in had got to, and so does a contact that
///   stops being a tap (past the touch slop, or the arena lost to a scrolling
///   ancestor or a long press); other contacts keep pressing. A primary
///   button released while another is held ends its press too. A keyboard
///   activation grows a released wave from the centre. A box too large for a
///   wave's extent to be finite grows no wave.
///
/// While a wave runs it carries the pressed alpha, so the state layer leaves
/// `Pressed` out; a press with no wave (a shared states controller, an
/// assistive activation) shows on the state layer. Under reduced motion, or
/// without a frame clock (no `VsyncScope` registry) to grow a wave, there is
/// no expanding circle: the state layer shows `Pressed` from the contact's
/// down to its up, and through the tap's pressed window after.
///
/// An idle well attaches no painter and records nothing. A state change or a
/// press that makes it visible rebuilds it with one; while the painter is
/// attached, state changes repaint through it with no build, and the last run
/// coming to rest rebuilds the well without it.
///
/// [`RippleScope`] provides the ambient [`RippleConfiguration`]; a scope with
/// no configuration turns the whole indication off.
///
/// [`InkWell`]: crate::InkWell
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RippleConfiguration {
    /// The feedback colour, or `None` for the well's own default.
    pub color: Option<Color>,
    /// The alpha each interaction state applies to the colour.
    pub alpha: StateLayerAlpha,
}

/// Provides a [`RippleConfiguration`] to the [`InkWell`](crate::InkWell)s
/// below it. `None` turns their ripple and state layer off.
///
/// Without a scope, wells use [`RippleConfiguration::default`].
///
/// ```rust
/// use flui_material::{RippleConfiguration, RippleScope};
/// use flui_sdk::painting::styling::Color;
/// use flui_sdk::widgets::SizedBox;
///
/// let tinted = RippleConfiguration { color: Some(Color::RED), ..Default::default() };
/// let _scope = RippleScope::new(Some(tinted), SizedBox::shrink());
/// let _without_ripples = RippleScope::new(None, SizedBox::shrink());
/// ```
#[derive(Clone)]
pub struct RippleScope {
    configuration: Option<RippleConfiguration>,
    child: BoxedView,
    site: CreationSite,
}

impl RippleScope {
    /// Provide `configuration` to `child`'s subtree.
    #[must_use]
    #[track_caller]
    pub fn new(configuration: Option<RippleConfiguration>, child: impl IntoView) -> Self {
        Self {
            configuration,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// The nearest scope's configuration, registering a dependency; the
    /// default configuration without a scope.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> Option<RippleConfiguration> {
        ctx.depend_on::<Self, _>(|scope| scope.configuration)
            .unwrap_or_else(|| Some(RippleConfiguration::default()))
    }
}

impl std::fmt::Debug for RippleScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RippleScope")
            .field("configuration", &self.configuration)
            .finish_non_exhaustive()
    }
}

impl InheritedView for RippleScope {
    type Data = Option<RippleConfiguration>;

    fn data(&self) -> &Self::Data {
        &self.configuration
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.configuration != old.configuration
    }
}

impl_inherited_view!(RippleScope, site = site);

/// State-layer fade into hover.
const HOVER_ENTER: Duration = Duration::from_millis(15);
/// State-layer fade into focus or a drag.
const FOCUS_ENTER: Duration = Duration::from_millis(45);
/// State-layer fade out of any state.
const STATE_EXIT: Duration = Duration::from_millis(150);
/// Wave fade-in, linear.
const WAVE_FADE_IN: Duration = Duration::from_millis(75);
/// Wave radius growth, fast-out-slow-in.
const WAVE_RADIUS: Duration = Duration::from_millis(225);
/// Wave fade-out after release or cancel, linear.
const WAVE_FADE_OUT: Duration = Duration::from_millis(150);
/// How far past the farthest corner a wave ends, in logical pixels.
const WAVE_END_OVERSHOOT: f64 = 10.0;
/// The start radius as a fraction of the longer side.
const WAVE_START_FRACTION: f64 = 0.3;
/// Waves kept at once; a press beyond it retires the oldest.
const MAX_WAVES: usize = 4;

/// What the indication resolves its colours from: the well's configuration
/// and the ambient values its state reads in `did_change_dependencies`.
#[derive(Clone)]
pub(crate) struct IndicationStyle {
    /// The well's explicit per-state colour, alpha included.
    pub(crate) overlay_color: WidgetStateProperty<Option<Color>>,
    /// The ambient configuration; `None` turns the indication off.
    pub(crate) configuration: Option<RippleConfiguration>,
    /// The colour used when neither the well nor the configuration names one.
    pub(crate) content_color: Option<Color>,
    /// Reduced motion: no waves, and the state layer shows `Pressed`.
    pub(crate) reduce_motion: bool,
    /// Whether a frame clock (a `VsyncScope` registry) drives the runs.
    /// Without one a wave could not grow, so the well behaves as under
    /// reduced motion.
    pub(crate) has_clock: bool,
    /// Whether the ambient state layer shows `FocusVisible`. A well that draws a
    /// focus ring shows focus with the ring alone, so its layer skips it; an
    /// explicit `overlay_color` still sees the state.
    pub(crate) focus_layer: bool,
}

impl IndicationStyle {
    fn ripples(&self) -> bool {
        self.configuration.is_some() && !self.reduce_motion && self.has_clock
    }

    /// The state layer's target colour for `states`, or `None` for no layer.
    fn layer_color(&self, states: WidgetStates) -> Option<Color> {
        let configuration = self.configuration?;
        if let Some(color) = self.overlay_color.resolve(&states) {
            return Some(color);
        }
        let base = configuration.color.or(self.content_color)?;
        let layered = if self.focus_layer {
            states
        } else {
            states.without_state(WidgetState::FocusVisible)
        };
        let alpha = configuration.alpha.resolve(layered);
        (alpha > 0.0).then(|| base.with_opacity(f64::from(base.opacity()) * alpha))
    }

    /// A wave's colour at full strength.
    fn wave_color(&self, states: WidgetStates) -> Option<Color> {
        let configuration = self.configuration?;
        if let Some(color) = self
            .overlay_color
            .resolve(&states.with_state(WidgetState::Pressed))
        {
            return Some(color);
        }
        let base = configuration.color.or(self.content_color)?;
        Some(base.with_opacity(f64::from(base.opacity()) * configuration.alpha.pressed))
    }
}

/// The place of the strongest interaction state of `states` among them, in the order of
/// [`StateLayerAlpha`]; 0 for none.
fn strength(states: WidgetStates) -> u8 {
    [
        WidgetState::Hovered,
        WidgetState::FocusVisible,
        WidgetState::Pressed,
        WidgetState::Dragged,
    ]
    .into_iter()
    .zip(1..)
    .filter(|&(state, _)| states.contains_state(state))
    .map(|(_, place)| place)
    .last()
    .unwrap_or(0)
}

/// The state layer's fade into `states`.
fn enter_duration(states: WidgetStates) -> Duration {
    if states.contains_state(WidgetState::Dragged)
        || states.contains_state(WidgetState::FocusVisible)
    {
        FOCUS_ENTER
    } else {
        HOVER_ENTER
    }
}

/// One expanding wave of the ripple.
struct Wave {
    /// Where the wave grows from, in the well's space; `None` is the centre.
    origin: Option<Point<f64>>,
    /// The contact that started it; `None` for a keyboard activation.
    pointer: Option<NonZeroU64>,
    run: WaveRun,
}

/// What moves a wave.
enum WaveRun {
    /// The raster side: the wave is a function of the time of its press and of its release.
    Stated(StatedRun),
    /// The UI thread's animations, where the raster side may not ([`MotionScope::track_start`]).
    Animated(AnimatedRun),
}

/// A wave the raster side draws by motion tracks.
#[derive(Debug, Clone, Copy)]
struct StatedRun {
    pressed: TrackTime,
    exit: Option<StatedExit>,
}

#[derive(Debug, Clone, Copy)]
struct StatedExit {
    /// When the fade-out begins: a release waits for the fade-in to complete.
    begins: TrackTime,
    /// The fade-in a cancel froze.
    fade_in_cap: Option<f64>,
}

impl StatedExit {
    fn ends(&self) -> TrackTime {
        self.begins.saturating_add(WAVE_FADE_OUT)
    }
}

impl StatedRun {
    /// The fade-in at `now`.
    fn fade_in(&self, now: TrackTime) -> f64 {
        let elapsed = now.saturating_duration_since(self.pressed);
        (duration_ms(elapsed) / duration_ms(WAVE_FADE_IN)).min(1.0)
    }

    /// The exit of a wave let go at `now`, or cancelled then.
    fn exit_at(&self, now: TrackTime, cancelled: bool) -> StatedExit {
        if cancelled {
            StatedExit {
                begins: now,
                fade_in_cap: Some(self.fade_in(now)),
            }
        } else {
            StatedExit {
                begins: now.max(self.pressed.saturating_add(WAVE_FADE_IN)),
                fade_in_cap: None,
            }
        }
    }

    fn finished(&self, now: TrackTime) -> bool {
        (self.exit).is_some_and(|exit| exit.ends() <= now)
    }

    /// The motion of a disc of the wave's last radius, `growth` times as large at the press, about
    /// `center` inside `shape`.
    fn motion(&self, center: Point, growth: f64, shape: RRect) -> Result<InkMotion, TrackError> {
        let linear = |start, duration, from, to| {
            CubicBezierTrack::try_new(CubicBezier::LINEAR, start, duration, from, to)
        };
        let [(x1, y1), (x2, y2)] = curves::FAST_OUT_SLOW_IN.control_points();
        let ease = CubicBezier::try_new(x1, y1, x2, y2)?;
        let grow = CubicBezierTrack::try_new(ease, self.pressed, WAVE_RADIUS, growth, 1.0)?;
        let motion = InkMotion::new()
            .clipped(shape)
            .transformed(TransformTrack::scale(grow.into(), center));
        let Some(exit) = self.exit else {
            return Ok(motion.faded(linear(self.pressed, WAVE_FADE_IN, 0.0, 1.0)?.into()));
        };
        let held = exit.fade_in_cap.unwrap_or(1.0);
        let motion = motion.faded(linear(exit.begins, WAVE_FADE_OUT, held, 0.0)?.into());
        Ok(match exit.fade_in_cap {
            None => motion.faded(linear(self.pressed, WAVE_FADE_IN, 0.0, 1.0)?.into()),
            Some(_) => motion,
        })
    }
}

/// A wave the UI thread animates.
struct AnimatedRun {
    /// Unit progress over [`WAVE_RADIUS`] since the press.
    enter: DrivenController,
    /// The repaint listener's subscription; detaches with the wave. Held for
    /// its drop; nothing reads it.
    #[expect(dead_code, reason = "the subscription detaches with the wave's drop")]
    listening: Subscription,
    /// The fade-out, once released or cancelled.
    exit: Option<WaveExit>,
    /// The fade-in a cancel froze.
    fade_in_cap: f64,
}

struct WaveExit {
    /// Unit progress over `total_ms`.
    run: DrivenController,
    /// The wait before the fade-out begins: the rest of the fade-in.
    delay_ms: f64,
    total_ms: f64,
    /// The repaint listener's subscription; detaches with the exit. Held for
    /// its drop; nothing reads it.
    #[expect(dead_code, reason = "the subscription detaches with the exit's drop")]
    listening: Subscription,
}

impl AnimatedRun {
    fn elapsed_ms(&self) -> f64 {
        self.enter.controller().value().clamp(0.0, 1.0) * duration_ms(WAVE_RADIUS)
    }

    fn fade_in(&self) -> f64 {
        (self.elapsed_ms() / duration_ms(WAVE_FADE_IN))
            .min(1.0)
            .min(self.fade_in_cap)
    }

    fn alpha(&self) -> f64 {
        let fade_out = self.exit.as_ref().map_or(1.0, |exit| {
            let elapsed = exit.run.controller().value().clamp(0.0, 1.0) * exit.total_ms;
            1.0 - ((elapsed - exit.delay_ms) / duration_ms(WAVE_FADE_OUT)).clamp(0.0, 1.0)
        });
        self.fade_in() * fade_out
    }

    fn finished(&self) -> bool {
        self.exit
            .as_ref()
            .is_some_and(|exit| exit.run.controller().status() == AnimationStatus::ForwardSettled)
    }
}

impl Wave {
    fn finished(&self, now: TrackTime) -> bool {
        match &self.run {
            WaveRun::Stated(run) => run.finished(now),
            WaveRun::Animated(run) => run.finished(),
        }
    }

    /// Centre, first radius and last radius in a box of `size`, or `None`
    /// when the box is too large for the wave's extent to be finite: a wave
    /// publishes no geometry it cannot represent, so such a well shows its
    /// state layer only.
    fn growth(&self, size: Size) -> Option<(Point<f64>, f64, f64)> {
        let center = self
            .origin
            .unwrap_or_else(|| Point::new(size.width / 2.0, size.height / 2.0));
        let farthest = [
            (0.0, 0.0),
            (size.width, 0.0),
            (0.0, size.height),
            (size.width, size.height),
        ]
        .into_iter()
        .map(|(x, y)| (x - center.x).hypot(y - center.y))
        .fold(0.0, f64::max);
        let start = WAVE_START_FRACTION * size.width.max(size.height);
        let end = farthest + WAVE_END_OVERSHOOT;
        let widest = start.max(end);
        let extent = [
            center.x - widest,
            center.x + widest,
            center.y - widest,
            center.y + widest,
        ];
        extent
            .iter()
            .all(|edge| edge.is_finite())
            .then_some((center, start, end))
    }

    /// Draws the wave in `color` at its full alpha inside `shape`, the well's of `size`.
    fn draw(&self, ctx: &mut CustomPaintContext<'_>, shape: RRect, size: Size, color: Color) {
        let Some((center, start, end)) = self.growth(size) else {
            return;
        };
        match &self.run {
            WaveRun::Stated(run) => match run.motion(center, start / end, shape) {
                Ok(motion) => ctx.draw_in_motion(&motion, |canvas| {
                    canvas.draw_circle(center, end, &Paint::fill(color));
                }),
                Err(error) => tracing::debug!(%error, "InkWell ripple has no motion to draw"),
            },
            WaveRun::Animated(run) => {
                let alpha = run.alpha();
                if alpha <= 0.0 {
                    return;
                }
                let progress = curves::FAST_OUT_SLOW_IN.transform(run.enter.controller().value());
                let radius = start + (end - start) * progress;
                let color = color.with_opacity(f64::from(color.opacity()) * alpha);
                ctx.draw_apart(|canvas| {
                    canvas.clip_rrect_with(shape, ClipOp::Intersect, Clip::AntiAlias);
                    canvas.draw_circle(center, radius, &Paint::fill(color));
                });
            }
        }
    }
}

fn duration_ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// A unit run over `duration` on `vsync` from `progress`, repainting through `repaint`.
/// When it settles forward, `settled` re-syncs the state layer. Returns the
/// run and the repaint listener's subscription beside it: hold both, drop
/// both.
fn start_run(
    label: &'static str,
    duration: Duration,
    vsync: Option<&Vsync>,
    repaint: &Rc<ChangeNotifier>,
    settled: Option<Weak<Indication>>,
    progress: f64,
) -> (DrivenController, Subscription) {
    let owner = AnimationController::builder(duration)
        .debug_label(label)
        .build_on(vsync);
    let notifier = Rc::clone(repaint);
    let listening = owner
        .controller()
        .listen(Rc::new(move || notifier.notify_listeners()));
    if let Some(indication) = settled {
        // Weak: the run must not keep its owner alive.
        owner
            .controller()
            .listen_status(Rc::new(move |status| {
                if status == AnimationStatus::ForwardSettled
                    && let Some(indication) = indication.upgrade()
                {
                    indication.sync();
                }
            }))
            .forget();
    }
    if let Err(error) = owner.controller().forward_from(progress) {
        tracing::debug!(?error, label, "InkWell ripple run failed to start");
    }
    (owner, listening)
}

/// The tasks and the clock of the UI runtime.
#[derive(Clone)]
pub(crate) struct Alarm {
    pub(crate) driver: AsyncDriver,
    pub(crate) timer: TimerHandle,
}

/// An [`InkWell`](crate::InkWell)'s state layer and ripple, shared by its
/// state, its pointer callbacks and its painter.
pub(crate) struct Indication {
    states: RefCell<WidgetStatesController>,
    style: RefCell<IndicationStyle>,
    /// The state layer's colour, `None` until its first visible target.
    layer: RefCell<Option<ColorMotion>>,
    /// The states whose colour the layer moves toward or shows; none where it shows nothing.
    layer_states_shown: Cell<WidgetStates>,
    waves: RefCell<Vec<Wave>>,
    /// The layer's repaint listener, held for its drop; `None` until the layer starts.
    layer_listening: RefCell<Option<Subscription>>,
    /// Contacts held on the well: pressed for the state layer while no
    /// wave carries the press.
    contacts: RefCell<Vec<NonZeroU64>>,
    scope: RefCell<MotionScope>,
    /// What ends the waves the raster side draws; `None` in a tree bound to no UI runtime.
    alarm: Option<Alarm>,
    /// The timer that ends the waves the raster side draws. Its report that their tracks rest may
    /// come first, and never comes for a wave the scene does not show: one out of view, in a box
    /// too large for it, or under motion reduced since.
    ending: RefCell<Option<TaskToken>>,
    /// Notified on every animation tick and style change.
    repaint: Rc<ChangeNotifier>,
    /// Rebuilds the well, so a press attaches the painter.
    rebuild: RebuildHandle,
    /// Whether the last build attached the painter.
    painted: Cell<bool>,
    /// Set by `dispose`: a disposed indication starts no state layer.
    disposed: Cell<bool>,
    /// This indication, for the runs' settle callbacks.
    this: Weak<Self>,
}

impl std::fmt::Debug for Indication {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Indication")
            .field("waves", &self.waves.borrow().len())
            .finish_non_exhaustive()
    }
}

impl Indication {
    /// An indication over `states`; `rebuild` is the well's, which a press,
    /// or the last run coming to rest, uses to attach or detach the painter.
    pub(crate) fn new(
        states: WidgetStatesController,
        style: IndicationStyle,
        rebuild: RebuildHandle,
        alarm: Option<Alarm>,
    ) -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| Self {
            states: RefCell::new(states),
            style: RefCell::new(style),
            layer: RefCell::new(None),
            layer_states_shown: Cell::new(WidgetStates::default()),
            waves: RefCell::new(Vec::new()),
            layer_listening: RefCell::new(None),
            contacts: RefCell::new(Vec::new()),
            scope: RefCell::default(),
            alarm,
            ending: RefCell::new(None),
            repaint: Rc::new(ChangeNotifier::new()),
            rebuild,
            painted: Cell::new(false),
            disposed: Cell::new(false),
            this: Weak::clone(this),
        })
    }

    /// The state layer's colour, made at its first visible target: a well
    /// nobody hovers, focuses or presses holds no animation (Flutter's
    /// `InkWell` makes its `InkHighlight` in `updateHighlight`, on the first
    /// state that shows one).
    fn start_layer(&self) {
        let layer = ColorMotion::new(
            "InkWell.state_layer",
            Color::TRANSPARENT,
            &self.scope.borrow(),
        );
        let notifier = Rc::clone(&self.repaint);
        let indication = Weak::clone(&self.this);
        // The listener lives as long as the layer's controller; it holds the
        // indication weakly.
        let listening = layer.listen(Rc::new(move || {
            notifier.notify_listeners();
            if let Some(indication) = indication.upgrade() {
                indication.detach_when_idle();
            }
        }));
        *self.layer_listening.borrow_mut() = Some(listening);
        *self.layer.borrow_mut() = Some(layer);
    }

    fn schedule_rebuild(&self) {
        self.rebuild
            .schedule(flui_sdk::view::RebuildReason::StateChange);
    }

    /// Whether anything is, or is about to be, visible: an idle well
    /// attaches no painter and records nothing. A run's listener may be called
    /// while the layer or the wave queue is borrowed, which reports as active.
    pub(crate) fn is_active(&self) -> bool {
        self.layer.try_borrow().map_or(true, |layer| {
            layer.as_ref().is_some_and(|layer| {
                !layer.target().is_transparent() || !layer.value().is_transparent()
            })
        }) || self.waves.try_borrow().map_or(true, |waves| {
            let now = self.now();
            waves.iter().any(|wave| !wave.finished(now))
        })
    }

    /// When something has become visible on a well whose last build attached
    /// no painter, rebuild so the painter attaches. A well that has it
    /// repaints through its listenable and does not rebuild.
    pub(crate) fn attach_when_active(&self) {
        if !self.painted.get() && self.is_active() {
            self.schedule_rebuild();
        }
    }

    /// Once the last run is at rest, rebuild so the painter detaches.
    fn detach_when_idle(&self) {
        if self.painted.get() && !self.is_active() {
            self.painted.set(false);
            self.schedule_rebuild();
        }
    }

    /// Record whether this build attached the painter. A build that attaches
    /// none finds the layer at rest, so it lets the layer go: a well back at
    /// rest holds no animation and no frame registration either.
    pub(crate) fn set_painted(&self, painted: bool) {
        self.painted.set(painted);
        if !painted {
            self.release_layer();
        }
    }

    /// Drop the layer's motion and its listener, each after its slot's borrow ends.
    fn release_layer(&self) {
        let listening = self.layer_listening.borrow_mut().take();
        drop(listening);
        self.layer_states_shown.set(WidgetStates::default());
        let layer = self.layer.borrow_mut().take();
        if let Some(mut layer) = layer {
            layer.dispose();
        }
    }

    /// The states the state layer shows: `Pressed` while a contact is held,
    /// unless a running wave carries the press.
    fn layer_states(&self, ripples: bool) -> WidgetStates {
        let mut states = self.states.borrow().value();
        if !self.contacts.borrow().is_empty() {
            states = states.with_state(WidgetState::Pressed);
        }
        let now = self.now();
        if ripples && (self.waves.borrow().iter()).any(|wave| !wave.finished(now)) {
            states = states.without_state(WidgetState::Pressed);
        }
        states
    }

    /// Follow `states` from now on.
    pub(crate) fn set_states(&self, states: WidgetStatesController) {
        *self.states.borrow_mut() = states;
    }

    /// The states controller the indication follows: the well's.
    pub(crate) fn states(&self) -> WidgetStatesController {
        self.states.borrow().clone()
    }

    /// The time the raster side's motions are read at: at rest without a clock.
    fn now(&self) -> TrackTime {
        self.scope.borrow().now().unwrap_or(TrackTime::REST)
    }

    /// The clock the indication runs on, `None` without a `VsyncScope`.
    pub(crate) fn vsync(&self) -> Option<Vsync> {
        self.scope.borrow().vsync().cloned()
    }

    /// Move every run to `scope`.
    pub(crate) fn bind(&self, scope: MotionScope) {
        if let Some(layer) = self.layer.borrow_mut().as_mut() {
            layer.follow(&scope);
        }
        for wave in self.waves.borrow_mut().iter_mut() {
            let WaveRun::Animated(run) = &mut wave.run else {
                continue;
            };
            let exit = run.exit.as_mut().map(|exit| &mut exit.run);
            for run in std::iter::once(&mut run.enter).chain(exit) {
                if let Err(error) = run.rebind(scope.vsync()) {
                    tracing::error!(%error, "InkWell ripple lost its frame registry");
                }
            }
        }
        *self.scope.borrow_mut() = scope;
    }

    /// Replace the style, then move the state layer toward it.
    pub(crate) fn update_style(&self, update: impl FnOnce(&mut IndicationStyle)) {
        update(&mut self.style.borrow_mut());
        self.sync();
    }

    /// Move the state layer toward the current states and repaint.
    pub(crate) fn sync(&self) {
        let ripples = self.style.borrow().ripples();
        let effective = self.layer_states(ripples);
        let target = (self.style.borrow().layer_color(effective))
            .filter(|color| !color.is_transparent())
            .unwrap_or(Color::TRANSPARENT);
        // A layer at rest that stays invisible needs no motion yet.
        if !target.is_transparent() && !self.disposed.get() && self.layer.borrow().is_none() {
            self.start_layer();
        }
        if let Some(layer) = self.layer.borrow_mut().as_mut()
            && layer.target() != target
        {
            let entered = strength(effective) >= strength(self.layer_states_shown.get());
            let duration = if entered && !target.is_transparent() {
                enter_duration(effective)
            } else {
                STATE_EXIT
            };
            let motion = MotionSpec::default()
                .duration(duration)
                .curve(curves::LINEAR);
            if layer.retarget(target, &motion) {
                self.layer_states_shown.set(if target.is_transparent() {
                    WidgetStates::default()
                } else {
                    effective
                });
            }
        }
        self.repaint.notify_listeners();
        self.detach_when_idle();
    }

    /// Press at `origin` (the centre when `None`) for `pointer`: a wave while
    /// ripples run, and a held contact for the state layer.
    pub(crate) fn press(&self, origin: Option<Point<f64>>, pointer: Option<NonZeroU64>) {
        let ripples = {
            let style = self.style.borrow();
            style.configuration.is_some().then(|| style.ripples())
        };
        let Some(ripples) = ripples else {
            return;
        };
        if let Some(pointer) = pointer {
            self.contacts.borrow_mut().push(pointer);
        }
        if ripples {
            let run = match self.track_start() {
                Some(pressed) => WaveRun::Stated(StatedRun {
                    pressed,
                    exit: None,
                }),
                None => WaveRun::Animated(self.animate(0.0)),
            };
            let wave = Wave {
                origin,
                pointer,
                run,
            };
            let now = self.now();
            let retired = {
                let mut waves = self.waves.borrow_mut();
                let (finished, mut kept): (Vec<_>, Vec<_>) =
                    waves.drain(..).partition(|wave| wave.finished(now));
                let overflow = kept.len().saturating_sub(MAX_WAVES - 1);
                let oldest: Vec<_> = kept.drain(..overflow).collect();
                kept.push(wave);
                *waves = kept;
                (finished, oldest)
            };
            // Retired runs drop after the queue's borrow is released.
            drop(retired);
        }
        self.sync();
        if !self.painted.get() {
            self.schedule_rebuild();
        }
    }

    /// End `pointer`'s press: its waves fade out once their fade-in
    /// completes.
    pub(crate) fn release(&self, pointer: Option<NonZeroU64>) {
        self.end(|held| held == pointer, false);
    }

    /// End `pointer`'s press now: its waves fade out at once.
    pub(crate) fn cancel(&self, pointer: Option<NonZeroU64>) {
        self.end(|held| held == pointer, true);
    }

    /// When a wave stated now starts, `None` where an animation has to run it.
    fn track_start(&self) -> Option<TrackTime> {
        self.alarm.as_ref()?;
        self.scope.borrow().track_start()
    }

    /// The animation of a wave from `progress` of its growth on.
    fn animate(&self, progress: f64) -> AnimatedRun {
        let (enter, listening) = start_run(
            "InkWell.ripple",
            WAVE_RADIUS,
            self.vsync().as_ref(),
            &self.repaint,
            None,
            progress,
        );
        AnimatedRun {
            enter,
            listening,
            exit: None,
            fade_in_cap: 1.0,
        }
    }

    /// Has an animation take over each wave `matches` selects that is still held, from where it
    /// is: a wave stated while runs moved with the clock is let go where they no longer do.
    fn animate_held(&self, matches: impl Fn(Option<NonZeroU64>) -> bool, now: TrackTime) {
        let held: Vec<(usize, f64)> = (self.waves.borrow().iter().enumerate())
            .filter(|(_, wave)| matches(wave.pointer))
            .filter_map(|(index, wave)| match &wave.run {
                WaveRun::Stated(run) if run.exit.is_none() => {
                    let elapsed = now.saturating_duration_since(run.pressed);
                    let progress = duration_ms(elapsed) / duration_ms(WAVE_RADIUS);
                    Some((index, progress.min(1.0)))
                }
                WaveRun::Stated(_) | WaveRun::Animated(_) => None,
            })
            .collect();
        for (index, progress) in held {
            let run = WaveRun::Animated(self.animate(progress));
            if let Some(wave) = self.waves.borrow_mut().get_mut(index) {
                wave.run = run;
            }
        }
    }

    /// Has a timer end the waves let go, once the fade-out of the last has run.
    fn arm_ending(&self, now: TrackTime) {
        let ends = |wave: &Wave| match &wave.run {
            WaveRun::Stated(run) => run.exit.as_ref().map(StatedExit::ends),
            WaveRun::Animated(_) => None,
        };
        let last = self.waves.borrow().iter().filter_map(ends).max();
        let Some((last, alarm)) = last.zip(self.alarm.as_ref()) else {
            // The report came first: nothing is left to wake for.
            drop(self.ending.take());
            return;
        };
        let sleep = alarm.timer.sleep(last.saturating_duration_since(now));
        let indication = Weak::clone(&self.this);
        let task = alarm.driver.spawn_local(Box::pin(async move {
            sleep.await;
            if let Some(indication) = indication.upgrade() {
                indication.end_stated_waves(indication.now());
            }
        }));
        drop(self.ending.replace(Some(task)));
    }

    fn end(&self, matches: impl Fn(Option<NonZeroU64>) -> bool, cancelled: bool) {
        self.contacts
            .borrow_mut()
            .retain(|&held| !matches(Some(held)));
        let vsync = self.vsync();
        let now = self.now();
        if self.track_start().is_none() {
            self.animate_held(&matches, now);
        }
        let mut ending = Vec::new();
        for (index, wave) in self.waves.borrow_mut().iter_mut().enumerate() {
            if !matches(wave.pointer) {
                continue;
            }
            match &mut wave.run {
                WaveRun::Stated(run) if run.exit.is_none() => {
                    run.exit = Some(run.exit_at(now, cancelled));
                }
                WaveRun::Animated(run) if run.exit.is_none() => {
                    let delay_ms = if cancelled {
                        0.0
                    } else {
                        (duration_ms(WAVE_FADE_IN) - run.elapsed_ms()).max(0.0)
                    };
                    ending.push((index, delay_ms, run.fade_in()));
                }
                WaveRun::Stated(_) | WaveRun::Animated(_) => {}
            }
        }
        self.arm_ending(now);
        for (index, delay_ms, fade_in) in ending {
            let total_ms = delay_ms + duration_ms(WAVE_FADE_OUT);
            let (run, listening) = start_run(
                "InkWell.ripple_exit",
                Duration::from_secs_f64(total_ms / 1000.0),
                vsync.as_ref(),
                &self.repaint,
                Some(Weak::clone(&self.this)),
                0.0,
            );
            let mut waves = self.waves.borrow_mut();
            if let Some(Wave {
                run: WaveRun::Animated(wave),
                ..
            }) = waves.get_mut(index)
            {
                if cancelled {
                    wave.fade_in_cap = fade_in;
                }
                wave.exit = Some(WaveExit {
                    run,
                    delay_ms,
                    total_ms,
                    listening,
                });
            }
        }
        self.sync();
    }

    /// Stop every run and let the state layer go for good: a `sync` after
    /// this starts none.
    pub(crate) fn dispose(&self) {
        self.disposed.set(true);
        let waves = std::mem::take(&mut *self.waves.borrow_mut());
        drop(waves);
        drop(self.ending.take());
        self.release_layer();
    }

    /// The raster side drew the runs that end by `at` to their end.
    fn motion_settled(&self, at: TrackTime) {
        if let Some(layer) = self.layer.borrow_mut().as_mut() {
            layer.settle(at);
        }
        if !self.end_stated_waves(at) {
            self.detach_when_idle();
        }
    }

    /// Lets the waves go that the raster side has drawn to their end by `at`, and answers whether
    /// there was one. An animated wave is let go by the next press.
    fn end_stated_waves(&self, at: TrackTime) -> bool {
        let stated = |wave: &Wave| matches!(wave.run, WaveRun::Stated(_));
        let gone: Vec<Wave> = (self.waves.borrow_mut())
            .extract_if(.., |wave| stated(wave) && wave.finished(at))
            .collect();
        let ended = !gone.is_empty();
        if ended {
            // A press the wave carried may still hold: the state layer takes it up.
            self.sync();
            self.detach_when_idle();
            self.arm_ending(self.now());
        }
        ended
    }

    /// Draws the waves inside `shape`, the well's of `size`.
    fn draw_waves(&self, ctx: &mut CustomPaintContext<'_>, shape: RRect, size: Size) {
        let states = self.states.borrow().value();
        let color = {
            let style = self.style.borrow();
            style.ripples().then(|| style.wave_color(states)).flatten()
        };
        let Some(color) = color else {
            return;
        };
        let now = self.now();
        for wave in self.waves.borrow().iter() {
            if !wave.finished(now) {
                wave.draw(ctx, shape, size, color);
            }
        }
    }
}

/// Paints an [`Indication`] under the well's child, clipped to its shape.
#[derive(Debug)]
pub(crate) struct IndicationPainter {
    pub(crate) indication: Rc<Indication>,
    pub(crate) shape: MaterialShape,
}

impl CustomPainter for IndicationPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        if !(size.width.is_finite() && size.height.is_finite())
            || size.width <= 0.0
            || size.height <= 0.0
        {
            return;
        }
        let shape = self.shape.to_rrect(size);
        if let Some(layer) = self.indication.layer.borrow().as_ref() {
            layer.draw(ctx, |canvas, color| {
                canvas.draw_rrect(shape, &Paint::fill(color));
            });
        }
        self.indication.draw_waves(ctx, shape, size);
    }

    fn writes_text(&self) -> bool {
        false
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>().is_none_or(|old| {
            !Rc::ptr_eq(&old.indication, &self.indication) || old.shape != self.shape
        })
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::clone(&self.indication.repaint) as Rc<dyn Listenable>)
    }

    fn motion_settled(&self, at: TrackTime) {
        self.indication.motion_settled(at);
    }

    /// The feedback is decoration: hits belong to the child and the well.
    fn hit_test(&self, _position: flui_sdk::geometry::Offset) -> Option<bool> {
        Some(false)
    }
}
