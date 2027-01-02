//! [`AnimatedAlign`] — animates its child's alignment when the target changes.

use std::rc::Rc;

use flui_animation::{
    AnimatedValue, Animation, AnimationRegistry, AnimationRegistryUpdate, MotionSpec, MotionUpdate,
    MotionValue,
};
use flui_foundation::{ChangeNotifier, CreationSite};
use flui_painting::Alignment;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, IntoView, ViewState};

use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::property_motion::{PropertyMotion, observed_property};
use crate::{Align, AnimatedBuilder};
use flui_view::environment::AnimationRegistryScope;

/// Animates the [`Alignment`] of its child within itself whenever a new
/// alignment is given.
///
/// The first build rests at its configured values. Later targets retain the
/// displayed alignment and factor velocities, using curve or spring motion.
/// Unchanged properties keep their existing trajectories and deadlines.
/// Driven by a binding under an [`AnimationRegistryScope`].
#[derive(Clone, StatefulView)]
pub struct AnimatedAlign {
    alignment: Alignment,
    width_factor: Option<f64>,
    height_factor: Option<f64>,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedAlign {
    /// Size the box to `factor` x the child's width, animating the factor when
    /// it changes.
    ///
    /// A present factor retains its own velocity when changed. Appearing or
    /// disappearing factors snap. Leaving it unset is not the same as
    /// setting `1.0`: an unset factor makes the box fill its constraints on
    /// that axis. Negative motion overshoot is clamped to zero at layout.
    #[must_use]
    pub fn width_factor(mut self, factor: f64) -> Self {
        self.width_factor = Some(factor);
        self
    }

    /// Size the box to `factor` x the child's height, animating the factor when
    /// it changes. See [`width_factor`](Self::width_factor).
    #[must_use]
    pub fn height_factor(mut self, factor: f64) -> Self {
        self.height_factor = Some(factor);
        self
    }

    /// Animate toward `alignment`, with no child yet, with the 200 ms default duration and
    /// an ease-in-out curve.
    #[track_caller]
    pub fn new(alignment: Alignment) -> Self {
        Self {
            alignment,
            width_factor: None,
            height_factor: None,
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
}

impl MotionBuilder for AnimatedAlign {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedAlign {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedAlign")
            .field("alignment", &self.alignment)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// State for [`AnimatedAlign`] — owns the persistent alignment animation.
#[derive(Debug)]
pub struct AnimatedAlignState {
    alignment: AnimatedValue<Alignment>,
    /// The alignment relay's subscription; lives beside its owner. Held for
    /// its drop; nothing reads it.
    #[expect(dead_code, reason = "the relay's subscription detaches with the state")]
    alignment_relay: Option<flui_foundation::Subscription>,
    width_factor: PropertyMotion<f64>,
    height_factor: PropertyMotion<f64>,
    notifications: Rc<ChangeNotifier>,
    animation_registry: Option<AnimationRegistry>,
    child: Child,
}

impl StatefulView for AnimatedAlign {
    type State = AnimatedAlignState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        let notifications = Rc::new(ChangeNotifier::new());
        let alignment = if self.alignment.to_vector().iter().all(|v| v.is_finite()) {
            self.alignment
        } else {
            Alignment::CENTER
        };
        let (alignment, alignment_relay) = observed_property(
            "AnimatedAlign.alignment",
            alignment,
            self.motion.clone(),
            &notifications,
            None,
        )
        .expect("BUG: initial alignment was made finite");
        AnimatedAlignState {
            alignment,
            alignment_relay: Some(alignment_relay),
            width_factor: PropertyMotion::try_new(
                "AnimatedAlign.width_factor",
                self.width_factor.filter(|v| v.is_finite()),
                self.motion.clone(),
                &notifications,
                None,
            )
            .expect("BUG: initial width factor was made finite"),
            height_factor: PropertyMotion::try_new(
                "AnimatedAlign.height_factor",
                self.height_factor.filter(|v| v.is_finite()),
                self.motion.clone(),
                &notifications,
                None,
            )
            .expect("BUG: initial height factor was made finite"),
            notifications,
            animation_registry: None,
            child: self.child.clone(),
        }
    }
}

impl ViewState<AnimatedAlign> for AnimatedAlignState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.animation_registry = AnimationRegistryScope::maybe_of(ctx);
        if let Err(error) = AnimationRegistryUpdate::run(|update| {
            update.rebind(&mut self.alignment, self.animation_registry.as_ref());
            self.width_factor
                .stage_binding(update, self.animation_registry.as_ref());
            self.height_factor
                .stage_binding(update, self.animation_registry.as_ref());
        }) {
            tracing::error!(%error, "alignment animation has no clock");
        }
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.init_state(ctx);
    }

    fn build(&self, _view: &AnimatedAlign, _ctx: &dyn BuildContext) -> impl IntoView {
        let alignment = self.alignment.animation();
        let width_factor = self.width_factor.animation();
        let height_factor = self.height_factor.animation();
        let child = self.child.clone();
        AnimatedBuilder::new(self.notifications.clone(), move || {
            // An unset factor leaves the axis filling its constraints.
            let mut align = Align::new(alignment.value());
            if let Some(factor) = &width_factor {
                align = align.width_factor(factor.value().max(0.0));
            }
            if let Some(factor) = &height_factor {
                align = align.height_factor(factor.value().max(0.0));
            }
            align.child_slot(child.clone())
        })
    }

    fn did_update_view(&mut self, _old_view: &AnimatedAlign, new_view: &AnimatedAlign) {
        self.child = new_view.child.clone();
        if !new_view.alignment.to_vector().iter().all(|v| v.is_finite())
            || new_view.width_factor.is_some_and(|v| !v.is_finite())
            || new_view.height_factor.is_some_and(|v| !v.is_finite())
        {
            tracing::warn!("alignment targets refused; retaining the published motion");
            return;
        }
        let width_relay = std::cell::Cell::new(None);
        let height_relay = std::cell::Cell::new(None);
        let result = MotionUpdate::run_with(
            |update| {
                update.retarget(
                    &mut self.alignment,
                    new_view.alignment,
                    new_view.motion.clone(),
                )?;
                width_relay.set(self.width_factor.stage(
                    update,
                    new_view.width_factor,
                    new_view.motion.clone(),
                    &self.notifications,
                    self.animation_registry.as_ref(),
                )?);
                height_relay.set(self.height_factor.stage(
                    update,
                    new_view.height_factor,
                    new_view.motion.clone(),
                    &self.notifications,
                    self.animation_registry.as_ref(),
                )?);
                Ok(())
            },
            || {
                if let Some(relay) = width_relay.take() {
                    relay.commit();
                }
                if let Some(relay) = height_relay.take() {
                    relay.commit();
                }
            },
        );
        if let Err(error) = result {
            tracing::warn!(%error, "alignment motion refused; retaining its admitted properties");
        }
    }

    fn dispose(&mut self) {
        MotionUpdate::run(|update| {
            update.dispose(&mut self.alignment);
            self.width_factor.stage_disposal(update);
            self.height_factor.stage_disposal(update);
            Ok(())
        })
        .expect("BUG: retiring motion owners has no preparation refusal");
    }
}
