//! [`AnimatedContainer`] — animates several [`Container`] properties at once.

use std::cell::Cell;
use std::rc::Rc;

use flui_animation::{Animation, MotionSpec, MotionUpdate, MotionValue, Vsync, VsyncUpdate};
use flui_foundation::geometry::{EdgeInsets, Matrix4};
use flui_foundation::{ChangeNotifier, CreationSite, Subscription};
use flui_painting::Alignment;
use flui_painting::styling::Color;
use flui_rendering::traits::Motion;
use flui_scheduler::ClockSource;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, ViewState};

use crate::animated::implicitly_animated::{ImplicitMotion, MotionBuilder, TransformTween};
use crate::animated::logical_length::LogicalLength;
use crate::animated::property_motion::{PropertyMotion, relay_to};
use crate::animated::tracked_motion::{StagedRun, TrackedMotion, clock_of};
use crate::{AnimatedBuilder, Container};
use flui_view::environment::VsyncScope;

/// Animates [`Container`]'s alignment, padding, color, width, height, margin and
/// transform whenever any of them changes.
///
/// Numeric properties retain independent component velocities and deadlines.
/// A property animates only across a present→present change; a property
/// that appears or disappears snaps (no value to interpolate from/to). An
/// overshooting curve may carry a value past its target; padding, margin, width
/// and height are clamped at zero, the other properties extrapolate.
/// Matrix replacement preserves the displayed decomposition with C⁰ continuity;
/// its progress has separate motion. Non-finite initial properties are omitted,
/// and non-finite updates preserve all previously admitted property targets.
///
/// Driven by a binding under a [`VsyncScope`]. Under a [`spring`](MotionBuilder::spring), a cubic
/// curve (the default) or a linear one the colour is stated once as a motion track that the raster
/// side draws with no frame from this tree, as [`AnimatedSlide`](crate::AnimatedSlide) says; a
/// refresh then repaints the background and nothing beside it.
#[derive(Clone, StatefulView)]
pub struct AnimatedContainer {
    alignment: Option<Alignment>,
    padding: Option<EdgeInsets>,
    color: Option<Color>,
    width: Option<f64>,
    height: Option<f64>,
    margin: Option<EdgeInsets>,
    transform: Option<Matrix4>,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedContainer {
    /// An animated container with no child and no properties set yet, the
    /// 200 ms default duration, and an ease-in-out curve.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            alignment: None,
            padding: None,
            color: None,
            width: None,
            height: None,
            margin: None,
            transform: None,
            motion: MotionSpec::default(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// Animate toward this alignment of the child within the container.
    #[must_use]
    pub fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = Some(alignment);
        self
    }

    /// Animate toward this inner padding.
    #[must_use]
    pub fn padding(mut self, padding: EdgeInsets) -> Self {
        self.padding = Some(padding);
        self
    }

    /// Animate toward this background color.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Animate toward this fixed width.
    #[must_use]
    pub fn width(mut self, width: f64) -> Self {
        self.width = Some(width);
        self
    }

    /// Animate toward this fixed height.
    #[must_use]
    pub fn height(mut self, height: f64) -> Self {
        self.height = Some(height);
        self
    }

    /// Animate toward this outer margin.
    #[must_use]
    pub fn margin(mut self, margin: EdgeInsets) -> Self {
        self.margin = Some(margin);
        self
    }

    /// Animate toward this paint transform, applied about the container's origin.
    ///
    /// The matrix interpolates by decomposition ([`Matrix4::lerp`]): rotation turns
    /// along the shorter arc, and a scale that starts or ends at zero takes the other
    /// end's rotation, so a scale-in from nothing grows without spinning.
    #[must_use]
    pub fn transform(mut self, transform: Matrix4) -> Self {
        self.transform = Some(transform);
        self
    }
}

impl Default for AnimatedContainer {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl MotionBuilder for AnimatedContainer {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedContainer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedContainer")
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// The motion of the background, stated as a track where the raster side can draw it. A run of the
/// animation in its place rebuilds the container.
#[derive(Debug)]
struct MovingColor {
    motion: TrackedMotion<Color>,
    /// Held for its drop.
    _relay: Subscription,
}

impl MovingColor {
    /// At rest at `color`.
    fn at(
        color: Color,
        motion: &MotionSpec,
        clock: Option<ClockSource>,
        vsync: Option<Vsync>,
        notifications: &Rc<ChangeNotifier>,
    ) -> Self {
        let animation =
            ImplicitMotion::new("AnimatedContainer.color", color, Color::TRANSPARENT, motion);
        let mut motion = TrackedMotion::over(animation, clock);
        motion.bind_to(vsync);
        let relay = relay_to(notifications, &motion.stream());
        Self {
            motion,
            _relay: relay,
        }
    }
}

/// What takes the place of the colour's motion once the update of all the properties is admitted.
enum StagedColor<'owners> {
    Run(StagedRun<'owners, Color>),
    Owner {
        slot: &'owners mut Option<MovingColor>,
        target: Option<Color>,
    },
}

/// State for [`AnimatedContainer`] — owns independent property trajectories.
#[derive(Debug)]
pub struct AnimatedContainerState {
    alignment: PropertyMotion<Alignment>,
    padding: PropertyMotion<EdgeInsets>,
    color: Option<MovingColor>,
    /// The clock a run of the colour is stated on, for one that appears later.
    clock: Option<ClockSource>,
    width: PropertyMotion<LogicalLength>,
    height: PropertyMotion<LogicalLength>,
    margin: PropertyMotion<EdgeInsets>,
    transform_progress: PropertyMotion<f64>,
    transform: TransformTween,
    notifications: Rc<ChangeNotifier>,
    vsync: Option<Vsync>,
    child: Child,
}

impl StatefulView for AnimatedContainer {
    type State = AnimatedContainerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let notifications = Rc::new(ChangeNotifier::new());
        let clock = clock_of(ctx);
        let transform = self.transform.filter(|m| m.m.iter().all(|v| v.is_finite()));
        let transform_progress = PropertyMotion::try_new(
            "AnimatedContainer.transform",
            transform.map(|_| 1.0),
            self.motion.clone(),
            &notifications,
            None,
        )
        .expect("BUG: initial transform progress is finite");
        AnimatedContainerState {
            alignment: PropertyMotion::try_new(
                "AnimatedContainer.alignment",
                self.alignment.filter(finite),
                self.motion.clone(),
                &notifications,
                None,
            )
            .expect("BUG: initial alignment was made finite"),
            padding: PropertyMotion::try_new(
                "AnimatedContainer.padding",
                self.padding.filter(finite),
                self.motion.clone(),
                &notifications,
                None,
            )
            .expect("BUG: initial padding was made finite"),
            color: (self.color).map(|color| {
                MovingColor::at(color, &self.motion, clock.clone(), None, &notifications)
            }),
            clock,
            width: PropertyMotion::try_new(
                "AnimatedContainer.width",
                self.width.filter(finite).map(LogicalLength),
                self.motion.clone(),
                &notifications,
                None,
            )
            .expect("BUG: initial width was made finite"),
            height: PropertyMotion::try_new(
                "AnimatedContainer.height",
                self.height.filter(finite).map(LogicalLength),
                self.motion.clone(),
                &notifications,
                None,
            )
            .expect("BUG: initial height was made finite"),
            margin: PropertyMotion::try_new(
                "AnimatedContainer.margin",
                self.margin.filter(finite),
                self.motion.clone(),
                &notifications,
                None,
            )
            .expect("BUG: initial margin was made finite"),
            transform: TransformTween::at_rest(transform),
            transform_progress,
            notifications,
            vsync: None,
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedContainer> for AnimatedContainerState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.vsync = VsyncScope::maybe_of(ctx);
        if let Err(error) = VsyncUpdate::run(|update| {
            self.alignment.stage_binding(update, self.vsync.as_ref());
            self.padding.stage_binding(update, self.vsync.as_ref());
            self.width.stage_binding(update, self.vsync.as_ref());
            self.height.stage_binding(update, self.vsync.as_ref());
            self.margin.stage_binding(update, self.vsync.as_ref());
            self.transform_progress
                .stage_binding(update, self.vsync.as_ref());
            if let Some(color) = &mut self.color {
                color.motion.stage_binding(update, self.vsync.clone());
            }
        }) {
            tracing::error!(%error, "container animation has no clock");
        }
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.init_state(ctx);
    }

    fn build(&self, _view: &AnimatedContainer, _ctx: &dyn BuildContext) -> impl IntoView {
        let progress = self.transform_progress.animation();
        let alignment = self.alignment.animation();
        let padding = self.padding.animation();
        let color =
            (self.color.as_ref()).map(|color| (color.motion.stream(), color.motion.track()));
        let width = self.width.animation();
        let height = self.height.animation();
        let margin = self.margin.animation();
        let transform = self.transform.clone();
        let child = self.child.clone();
        AnimatedBuilder::new(self.notifications.clone(), move || {
            // An overshooting curve extrapolates the tweens past their targets; the
            // insets and the size are clamped into their non-negative domain here,
            // where they meet the property (ADR-0149).
            let mut container = Container::new();
            if let Some(value) = &alignment {
                container = container.alignment(value.value());
            }
            if let Some(value) = &padding {
                container = container.padding(value.value().clamp_non_negative());
            }
            if let Some((value, track)) = &color {
                container = container.color(value.value()).color_track(track.clone());
            }
            if let Some(value) = &width {
                container = container.width(non_negative(value.value().0));
            }
            if let Some(value) = &height {
                container = container.height(non_negative(value.value().0));
            }
            if let Some(value) = &margin {
                container = container.margin(value.value().clamp_non_negative());
            }
            if let Some(progress) = &progress
                && let Some(value) = transform.current(progress.value())
            {
                container = container
                    .transform(value)
                    .transform_motion(Motion::when(progress.is_animating()));
            }
            container.child_slot(child.clone())
        })
    }

    fn did_update_view(&mut self, _old_view: &AnimatedContainer, new_view: &AnimatedContainer) {
        self.child = new_view.child.clone();
        if new_view.alignment.as_ref().is_some_and(|v| !finite(v))
            || new_view.padding.as_ref().is_some_and(|v| !finite(v))
            || new_view.width.is_some_and(|v| !v.is_finite())
            || new_view.height.is_some_and(|v| !v.is_finite())
            || new_view.margin.as_ref().is_some_and(|v| !finite(v))
            || new_view
                .transform
                .is_some_and(|m| m.m.iter().any(|v| !v.is_finite()))
        {
            tracing::warn!("container targets refused; retaining published motion");
            return;
        }
        let restart = self.transform.animates_toward(new_view.transform.as_ref());
        let restart_at = restart.then(|| {
            self.transform_progress
                .animation()
                .expect("BUG: an existing matrix has a progress owner")
                .value()
        });
        let color = Cell::new(None);
        // Closed once the others have told of their change.
        let mut gone = None;
        let result = MotionUpdate::run_with(
            |update| {
                self.alignment.stage(
                    update,
                    new_view.alignment,
                    new_view.motion.clone(),
                    &self.notifications,
                    self.vsync.as_ref(),
                )?;
                self.padding.stage(
                    update,
                    new_view.padding,
                    new_view.motion.clone(),
                    &self.notifications,
                    self.vsync.as_ref(),
                )?;
                self.width.stage(
                    update,
                    new_view.width.map(LogicalLength),
                    new_view.motion.clone(),
                    &self.notifications,
                    self.vsync.as_ref(),
                )?;
                self.height.stage(
                    update,
                    new_view.height.map(LogicalLength),
                    new_view.motion.clone(),
                    &self.notifications,
                    self.vsync.as_ref(),
                )?;
                self.margin.stage(
                    update,
                    new_view.margin,
                    new_view.motion.clone(),
                    &self.notifications,
                    self.vsync.as_ref(),
                )?;
                if restart {
                    self.transform_progress.stage_restart(
                        update,
                        0.0,
                        1.0,
                        new_view.motion.clone(),
                    )?;
                } else {
                    self.transform_progress.stage(
                        update,
                        new_view.transform.map(|_| 1.0),
                        new_view.motion.clone(),
                        &self.notifications,
                        self.vsync.as_ref(),
                    )?;
                }
                color.set(match (&mut self.color, new_view.color) {
                    (Some(color), Some(target)) => color
                        .motion
                        .stage(update, target, &new_view.motion)?
                        .map(StagedColor::Run),
                    // An appearing colour has no value to come from.
                    (slot, target) => Some(StagedColor::Owner { slot, target }),
                });
                Ok(())
            },
            || {
                self.transform.retarget(new_view.transform, restart_at);
                match color.take() {
                    Some(StagedColor::Run(run)) => run.commit(),
                    Some(StagedColor::Owner { slot, target }) => {
                        let next = target.map(|color| {
                            MovingColor::at(
                                color,
                                &new_view.motion,
                                self.clock.clone(),
                                self.vsync.clone(),
                                &self.notifications,
                            )
                        });
                        gone = std::mem::replace(slot, next);
                    }
                    None => {}
                }
            },
        );
        if let Err(error) = result {
            tracing::warn!(%error, "container motion refused; retaining its admitted properties");
        }
        if let Some(mut gone) = gone {
            gone.motion.dispose();
        }
    }

    fn dispose(&mut self) {
        MotionUpdate::run(|update| {
            self.alignment.stage_disposal(update);
            self.padding.stage_disposal(update);
            self.width.stage_disposal(update);
            self.height.stage_disposal(update);
            self.margin.stage_disposal(update);
            self.transform_progress.stage_disposal(update);
            if let Some(color) = &mut self.color {
                color.motion.stage_disposal(update);
            }
            Ok(())
        })
        .expect("BUG: retiring motion owners has no preparation refusal");
    }
}

/// Clamp finite motion overshoot at the layout property's boundary (ADR-0149).
fn non_negative(value: f64) -> f64 {
    if value < 0.0 { 0.0 } else { value }
}

fn finite<T: MotionValue>(value: &T) -> bool {
    value.to_vector().as_ref().iter().all(|v| v.is_finite())
}
