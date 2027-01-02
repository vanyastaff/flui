//! [`AnimatedContainer`] — animates several [`Container`] properties at once.

use std::cell::Cell;
use std::rc::Rc;

use flui_animation::{
    Animation, AnimationRegistry, AnimationRegistryUpdate, MotionSpec, MotionUpdate, MotionValue,
};
use flui_foundation::geometry::{EdgeInsets, Matrix4};
use flui_foundation::{ChangeNotifier, CreationSite, Subscription};
use flui_layer::DecorationTrack;
use flui_painting::Alignment;
use flui_painting::styling::{BoxDecoration, Color};
use flui_rendering::traits::TransformMotion;
use flui_scheduler::ClockSource;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, ViewState};

use crate::animated::implicitly_animated::{ImplicitMotion, MotionBuilder, TransformTween};
use crate::animated::logical_length::LogicalLength;
use crate::animated::property_motion::{PropertyMotion, relay_to};
use crate::animated::sent_motion::{SentMotion, StagedSend};
use crate::animated::tracked_motion::{StagedRun, TrackedMotion, clock_of};
use crate::container::GroundTracks;
use crate::{AnimatedBuilder, Container};
use flui_view::environment::AnimationRegistryScope;

/// Animates [`Container`]'s alignment, padding, color, decoration, width, height, margin and
/// transform whenever any of them changes.
///
/// Numeric properties retain independent component velocities and deadlines.
/// A property animates only across a present→present change; a property
/// that appears or disappears snaps (no value to interpolate from/to). An
/// overshooting curve may carry a value past its target; padding, margin, width
/// and height are clamped at zero, the other properties extrapolate.
/// Matrix replacement preserves the displayed decomposition with C⁰ continuity;
/// its progress has separate motion. Non-finite initial numbers are omitted, and an update with one
/// preserves all previously admitted property targets; a decoration is taken as it is given.
///
/// Driven by a binding under an [`AnimationRegistryScope`]. Under a
/// [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the colour and
/// the decoration are each stated once as a motion track that the raster side draws with no frame
/// from this tree, as [`AnimatedSlide`](crate::AnimatedSlide) says; a refresh then repaints the
/// background and nothing beside it. A border that changes its widths moves the child, so the tree
/// moves that decoration.
///
/// ```
/// use flui_painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
/// use flui_widgets::{AnimatedContainer, Text};
///
/// // A chip that rounds off and takes a colour once it is chosen.
/// fn chip(chosen: bool) -> AnimatedContainer {
///     let (color, radius) = if chosen { (Color::rgb(90, 180, 250), 16.0) } else { (Color::WHITE, 4.0) };
///     let look = BoxDecoration::with_color(color).set_border_radius(Some(BorderRadius::circular(radius)));
///     AnimatedContainer::new().height(32.0).decoration(look).child(Text::new("Metric"))
/// }
/// # let _ = chip(true);
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedContainer {
    alignment: Option<Alignment>,
    padding: Option<EdgeInsets>,
    color: Option<Color>,
    decoration: Option<BoxDecoration>,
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
            decoration: None,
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

    /// Animate toward this background color, painted over the [`decoration`](Self::decoration).
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Animate toward this decoration, as [`BoxDecoration::lerp`] blends the two.
    #[must_use]
    pub fn decoration(mut self, decoration: BoxDecoration) -> Self {
        self.decoration = Some(decoration);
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
        animation_registry: Option<AnimationRegistry>,
        notifications: &Rc<ChangeNotifier>,
    ) -> Self {
        let animation =
            ImplicitMotion::new("AnimatedContainer.color", color, Color::TRANSPARENT, motion);
        let mut motion = TrackedMotion::over(animation, clock);
        motion.bind_to(animation_registry);
        let relay = relay_to(notifications, &motion.stream());
        Self {
            motion,
            _relay: relay,
        }
    }
}

/// The motion of the decoration, as [`MovingColor`] is of the background.
#[derive(Debug)]
struct MovingDecoration {
    motion: SentMotion<DecorationTrack>,
    /// Held for its drop.
    _relay: Subscription,
}

impl MovingDecoration {
    /// At rest at `decoration`.
    fn at(
        decoration: BoxDecoration,
        motion: &MotionSpec,
        clock: Option<ClockSource>,
        animation_registry: Option<AnimationRegistry>,
        notifications: &Rc<ChangeNotifier>,
    ) -> Self {
        let label = "AnimatedContainer.decoration";
        let mut motion = SentMotion::on(label, decoration, motion, clock);
        motion.bind_to(animation_registry);
        let motion = motion.tracked_where(insets_alike);
        let relay = motion.relay_to(notifications);
        Self {
            motion,
            _relay: relay,
        }
    }
}

/// Whether the borders of both inset the child alike.
fn insets_alike(one: &BoxDecoration, other: &BoxDecoration) -> bool {
    let sides = |decoration: &BoxDecoration| {
        let border = decoration.border.unwrap_or_default();
        // A share past either end is that end, and one that is not a number is inside: so it is drawn.
        let align = |share: f64| share.clamp(0.0, 1.0).max(0.0);
        [border.top, border.right, border.bottom, border.left]
            .map(|side| side.map(|side| (side.width, align(side.stroke_align), side.style)))
    };
    sides(one) == sides(other)
}

/// What takes the place of the colour's motion once the update of all the properties is admitted.
enum StagedColor<'owners> {
    Run(StagedRun<'owners, Color>),
    Owner {
        slot: &'owners mut Option<MovingColor>,
        target: Option<Color>,
    },
}

/// As [`StagedColor`], of the decoration.
enum StagedDecoration<'owners> {
    Run(Box<StagedSend<'owners, DecorationTrack>>),
    /// The decoration of the view comes or goes.
    Owner(&'owners mut Option<MovingDecoration>),
}

/// State for [`AnimatedContainer`] — owns independent property trajectories.
#[derive(Debug)]
pub struct AnimatedContainerState {
    alignment: PropertyMotion<Alignment>,
    padding: PropertyMotion<EdgeInsets>,
    color: Option<MovingColor>,
    decoration: Option<MovingDecoration>,
    /// The clock a run of the colour or the decoration is stated on, for one that appears later.
    clock: Option<ClockSource>,
    width: PropertyMotion<LogicalLength>,
    height: PropertyMotion<LogicalLength>,
    margin: PropertyMotion<EdgeInsets>,
    transform_progress: PropertyMotion<f64>,
    transform: TransformTween,
    notifications: Rc<ChangeNotifier>,
    animation_registry: Option<AnimationRegistry>,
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
            decoration: (self.decoration.clone()).map(|decoration| {
                let clock = clock.clone();
                MovingDecoration::at(decoration, &self.motion, clock, None, &notifications)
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
            animation_registry: None,
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedContainer> for AnimatedContainerState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.animation_registry = AnimationRegistryScope::maybe_of(ctx);
        if let Err(error) = AnimationRegistryUpdate::run(|update| {
            self.alignment
                .stage_binding(update, self.animation_registry.as_ref());
            self.padding
                .stage_binding(update, self.animation_registry.as_ref());
            self.width
                .stage_binding(update, self.animation_registry.as_ref());
            self.height
                .stage_binding(update, self.animation_registry.as_ref());
            self.margin
                .stage_binding(update, self.animation_registry.as_ref());
            self.transform_progress
                .stage_binding(update, self.animation_registry.as_ref());
            if let Some(color) = &mut self.color {
                color
                    .motion
                    .stage_binding(update, self.animation_registry.clone());
            }
            if let Some(decoration) = &mut self.decoration {
                (decoration.motion).stage_binding(update, self.animation_registry.clone());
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
        let color = (self.color.as_ref()).map(|color| color.motion.stream());
        let decoration = (self.decoration.as_ref()).map(|decoration| decoration.motion.source());
        let tracks = GroundTracks {
            color: (self.color.as_ref()).and_then(|color| color.motion.track()),
            decoration: (self.decoration.as_ref()).and_then(|moving| moving.motion.track()),
        };
        let tracks =
            (tracks.color.is_some() || tracks.decoration.is_some()).then(|| Rc::new(tracks));
        let width = self.width.animation();
        let height = self.height.animation();
        let margin = self.margin.animation();
        let transform = self.transform.clone();
        let child = self.child.clone();
        AnimatedBuilder::new(self.notifications.clone(), move || {
            // An overshooting curve extrapolates the tweens past their targets; the
            // insets and the size are clamped into their non-negative domain here,
            // where they meet the property (ADR-0149).
            let mut container = Container::new().tracks(tracks.clone());
            if let Some(value) = &alignment {
                container = container.alignment(value.value());
            }
            if let Some(value) = &padding {
                container = container.padding(value.value().clamp_non_negative());
            }
            if let Some(value) = &color {
                container = container.color(value.value());
            }
            if let Some(value) = &decoration {
                container = container.decoration(value.value());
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
                    .transform_motion(TransformMotion::when(progress.is_animating()));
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
        let decoration = Cell::new(None);
        let relays = std::cell::RefCell::new(smallvec::SmallVec::<[_; 6]>::new());
        // Closed once the others have told of their change.
        let mut gone = None;
        let mut gone_decoration = None;
        let mut replaced = None;
        let result = MotionUpdate::run_with(
            |update| {
                if let Some(staged) = self.alignment.stage(
                    update,
                    new_view.alignment,
                    new_view.motion.clone(),
                    &self.notifications,
                    self.animation_registry.as_ref(),
                )? {
                    relays.borrow_mut().push(staged);
                }
                if let Some(staged) = self.padding.stage(
                    update,
                    new_view.padding,
                    new_view.motion.clone(),
                    &self.notifications,
                    self.animation_registry.as_ref(),
                )? {
                    relays.borrow_mut().push(staged);
                }
                if let Some(staged) = self.width.stage(
                    update,
                    new_view.width.map(LogicalLength),
                    new_view.motion.clone(),
                    &self.notifications,
                    self.animation_registry.as_ref(),
                )? {
                    relays.borrow_mut().push(staged);
                }
                if let Some(staged) = self.height.stage(
                    update,
                    new_view.height.map(LogicalLength),
                    new_view.motion.clone(),
                    &self.notifications,
                    self.animation_registry.as_ref(),
                )? {
                    relays.borrow_mut().push(staged);
                }
                if let Some(staged) = self.margin.stage(
                    update,
                    new_view.margin,
                    new_view.motion.clone(),
                    &self.notifications,
                    self.animation_registry.as_ref(),
                )? {
                    relays.borrow_mut().push(staged);
                }
                if restart {
                    self.transform_progress.stage_restart(
                        update,
                        0.0,
                        1.0,
                        new_view.motion.clone(),
                    )?;
                } else if let Some(staged) = self.transform_progress.stage(
                    update,
                    new_view.transform.map(|_| 1.0),
                    new_view.motion.clone(),
                    &self.notifications,
                    self.animation_registry.as_ref(),
                )? {
                    relays.borrow_mut().push(staged);
                }
                color.set(match (&mut self.color, new_view.color) {
                    (Some(color), Some(target)) => color
                        .motion
                        .stage(update, target, &new_view.motion)?
                        .map(StagedColor::Run),
                    // An appearing colour has no value to come from.
                    (slot, target) => Some(StagedColor::Owner { slot, target }),
                });
                decoration.set(match (&mut self.decoration, &new_view.decoration) {
                    (Some(decoration), Some(target)) => decoration
                        .motion
                        .stage(update, target.clone(), &new_view.motion)?
                        .map(|run| StagedDecoration::Run(Box::new(run))),
                    (slot, _) => Some(StagedDecoration::Owner(slot)),
                });
                Ok(())
            },
            || {
                for relay in relays.borrow_mut().drain(..) {
                    relay.commit();
                }
                self.transform.retarget(new_view.transform, restart_at);
                match color.take() {
                    Some(StagedColor::Run(run)) => run.commit(),
                    Some(StagedColor::Owner { slot, target }) => {
                        let next = target.map(|color| {
                            MovingColor::at(
                                color,
                                &new_view.motion,
                                self.clock.clone(),
                                self.animation_registry.clone(),
                                &self.notifications,
                            )
                        });
                        gone = std::mem::replace(slot, next);
                    }
                    None => {}
                }
                match decoration.take() {
                    Some(StagedDecoration::Run(run)) => replaced = Some(run.commit()),
                    Some(StagedDecoration::Owner(slot)) => {
                        let next = new_view.decoration.clone().map(|decoration| {
                            MovingDecoration::at(
                                decoration,
                                &new_view.motion,
                                self.clock.clone(),
                                self.animation_registry.clone(),
                                &self.notifications,
                            )
                        });
                        gone_decoration = std::mem::replace(slot, next);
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
        if let Some(mut gone) = gone_decoration {
            gone.motion.dispose();
        }
        drop(replaced);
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
            if let Some(decoration) = &mut self.decoration {
                decoration.motion.stage_disposal(update);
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
