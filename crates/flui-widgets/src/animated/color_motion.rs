//! A colour in motion for a painter's own drawing, moved by the raster side where it can be.

use flui_animation::{AnimationRegistry, MotionSpec};
use flui_foundation::{Listenable, ListenerCallback, Subscription};
use flui_layer::TrackTime;
use flui_painting::Canvas;
use flui_painting::styling::Color;
use flui_rendering::delegates::CustomPaintContext;
use flui_scheduler::ClockSource;
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::LifecycleContext;

use super::implicitly_animated::ImplicitMotion;
use super::tracked_motion::{TrackedMotion, clock_of};

/// What the motion of a subtree runs on: its registry of animations and the clock of the UI
/// runtime. A state reads it in `init_state` and `did_change_dependencies`, and may start a
/// [`ColorMotion`] on it at any time after.
#[derive(Debug, Clone, Default)]
pub struct MotionScope {
    animation_registry: Option<AnimationRegistry>,
    clock: Option<ClockSource>,
}

impl MotionScope {
    /// The scope around `ctx`'s element, registering a dependency on its
    /// [`AnimationRegistryScope`].
    #[must_use]
    pub fn of(ctx: &dyn LifecycleContext) -> Self {
        Self {
            animation_registry: AnimationRegistryScope::maybe_of(ctx),
            clock: clock_of(ctx),
        }
    }

    /// The registry of animations, `None` without an [`AnimationRegistryScope`].
    #[must_use]
    pub fn animation_registry(&self) -> Option<&AnimationRegistry> {
        self.animation_registry.as_ref()
    }

    /// The time on the clock motion tracks are drawn by, for a run a painter states itself
    /// ([`CustomPaintContext::draw_in_motion`]); `None` in a tree bound to no UI runtime.
    #[must_use]
    pub fn now(&self) -> Option<TrackTime> {
        self.clock.as_ref().map(|clock| TrackTime::now(clock))
    }

    /// When a run that starts now starts, where the raster side may draw it. `None` where an
    /// animation has to run it: a clock slowed or paused, reduced motion, a subtree muted by
    /// [`TickerMode`](crate::TickerMode), or a tree bound to no UI runtime.
    #[must_use]
    pub fn track_start(&self) -> Option<TrackTime> {
        (self.animation_registry.as_ref())
            .is_some_and(AnimationRegistry::runs_in_real_time)
            .then(|| self.now())
            .flatten()
    }
}

/// The colour a [`CustomPainter`](flui_rendering::delegates::CustomPainter) draws a part of its
/// picture in, which goes to each new target from the colour shown.
///
/// A run by a spring, a cubic or a linear curve is stated once, as a motion track (ADR-0439 §2):
/// the painter is called at its start and at its end, and the raster side draws every frame
/// between. Any other motion, a clock slowed or paused and reduced motion run as an
/// [`AnimatedValue`](flui_animation::AnimatedValue) does, and [`listen`](Self::listen) tells of
/// each new value.
///
/// The painter
/// - repaints when it retargets the colour and when the colour tells of a value;
/// - draws through [`draw`](Self::draw);
/// - hands on [`CustomPainter::motion_settled`](flui_rendering::delegates::CustomPainter::motion_settled)
///   to [`settle`](Self::settle).
///
/// ```
/// use std::cell::RefCell;
/// use std::rc::Rc;
///
/// use flui_foundation::{ChangeNotifier, Listenable};
/// use flui_foundation::geometry::{Point, Rect};
/// use flui_layer::TrackTime;
/// use flui_painting::paint::Paint;
/// use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
/// use flui_widgets::ColorMotion;
///
/// #[derive(Debug)]
/// struct Lamp {
///     color: Rc<RefCell<ColorMotion>>,
///     repaint: Rc<ChangeNotifier>,
/// }
///
/// impl CustomPainter for Lamp {
///     fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
///         let whole = Rect::from_origin_size(Point::ZERO, ctx.size());
///         self.color.borrow().draw(ctx, |canvas, color| {
///             canvas.draw_rect(whole, &Paint::fill(color));
///         });
///     }
///
///     fn repaint(&self) -> Option<Rc<dyn Listenable>> {
///         Some(self.repaint.clone())
///     }
///
///     fn motion_settled(&self, at: TrackTime) {
///         self.color.borrow_mut().settle(at);
///     }
///
///     fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
///         true
///     }
/// }
/// ```
#[derive(Debug)]
pub struct ColorMotion {
    motion: TrackedMotion<Color>,
}

impl ColorMotion {
    /// At rest at `color`, to move on `scope`; `label` names it in the log and in tools.
    #[must_use]
    pub fn new(label: &'static str, color: Color, scope: &MotionScope) -> Self {
        let animation =
            ImplicitMotion::new(label, color, Color::TRANSPARENT, &MotionSpec::default());
        let mut motion = TrackedMotion::over(animation, scope.clock.clone());
        motion.bind_to(scope.animation_registry.clone());
        Self { motion }
    }

    /// Follow `scope` from now on.
    pub fn follow(&mut self, scope: &MotionScope) {
        self.motion.set_clock(scope.clock.clone());
        self.motion.bind_to(scope.animation_registry.clone());
    }

    /// Move toward `target` from the colour and the velocity shown now. The same target under the
    /// same motion leaves the run alone, and a run turned back is shortened. Returns whether the
    /// motion was admitted; one that is not leaves the colour as it was.
    pub fn retarget(&mut self, target: Color, motion: &MotionSpec) -> bool {
        self.motion.retarget(target, motion)
    }

    /// The colour shown now.
    #[must_use]
    pub fn value(&self) -> Color {
        self.motion.value()
    }

    /// The colour the motion goes to.
    #[must_use]
    pub fn target(&self) -> Color {
        *self.motion.target()
    }

    /// Calls `listener` at each value of a run the UI thread draws, and at the start of one the
    /// raster side does.
    pub fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.motion.stream().listen(listener)
    }

    /// The raster side drew each run that ends by `at` to its end; returns whether it has none left
    /// to draw. A run the UI thread draws is not counted: [`Self::listen`] tells of it.
    pub fn settle(&mut self, at: TrackTime) -> bool {
        self.motion.settle(at)
    }

    /// Draws with `draw`, all of it in the one colour it is handed, from the origin of the box, as
    /// [`CustomPaintContext::draw_in_moving_color`] says. A colour at rest that shows nothing
    /// draws nothing.
    pub fn draw(&self, ctx: &mut CustomPaintContext<'_>, draw: impl FnOnce(&mut Canvas, Color)) {
        if let Some(track) = self.motion.track() {
            ctx.draw_in_moving_color(&track, draw);
            return;
        }
        let color = self.value();
        ctx.draw_apart(|canvas| {
            if !color.is_transparent() {
                draw(canvas, color);
            }
        });
    }

    /// End the motion for good: the colour stays as it is and leaves the registry.
    pub fn dispose(&mut self) {
        self.motion.dispose();
    }
}
