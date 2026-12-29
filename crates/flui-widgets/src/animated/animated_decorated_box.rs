//! [`AnimatedDecoratedBox`]: decorates its box, and moves to a new decoration.

use std::rc::Rc;

use flui_animation::{Animation, MotionSpec};
use flui_foundation::CreationSite;
use flui_layer::DecorationTrack;
use flui_objects::{DecorationPosition, RenderAnimatedDecoratedBox};
use flui_painting::styling::BoxDecoration;
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{
    Child, ConfiguredView, IntoView, RenderObjectContext, ViewState, impl_render_view,
};

use crate::animated::implicitly_animated::MotionBuilder;
use crate::animated::sent_motion::SentMotion;

/// Paints a [`BoxDecoration`] behind its child, and moves to a new one through a transition: the fill,
/// the gradient, the border, the corners and the shadows together, as [`BoxDecoration::lerp`] blends
/// them.
///
/// Under a [`spring`](MotionBuilder::spring), a cubic curve (the default) or a linear one the whole
/// motion is stated once as a motion track (ADR-0439 §2): the raster side draws every frame of it, with
/// none from this tree. A box sent to a third decoration midway goes on from what it shows, at the speed
/// it has where all of them [have the same parts](BoxDecoration::blends_evenly_with). Under another motion, or a clock slowed or paused, the tree moves the decoration, and a new
/// target starts from the one shown, at rest.
///
/// The box is laid out and hit as [`DecoratedBox`](crate::DecoratedBox)'s, by the decoration it goes to. That is the widget for a
/// decoration that stays, and [`RepeatingDecoratedBox`](crate::RepeatingDecoratedBox) the one for a decoration that moves without end.
///
/// ```
/// use flui_foundation::geometry::Offset;
/// use flui_painting::styling::{
///     BorderRadius, BorderRadiusExt, BoxDecoration, BoxShadow, Color, Gradient, LinearGradient,
/// };
/// use flui_widgets::{AnimatedDecoratedBox, Text};
///
/// // A card that rises and lights up under the pointer.
/// fn card(hovered: bool) -> AnimatedDecoratedBox {
///     let (lift, sheen) = if hovered { (12.0, Color::rgb(90, 180, 250)) } else { (2.0, Color::WHITE) };
///     let shadow = BoxShadow::new(Color::rgba(0, 0, 0, 60), Offset::new(0.0, lift), 2.0 * lift, 0.0);
///     let look = BoxDecoration::with_gradient(Gradient::Linear(LinearGradient::diagonal([Color::WHITE, sheen])))
///         .set_border_radius(Some(BorderRadius::circular(12.0)))
///         .set_box_shadow(Some(vec![shadow]));
///     AnimatedDecoratedBox::new(look).child(Text::new("Weather"))
/// }
/// # let _ = card(true);
/// ```
#[derive(Clone, StatefulView)]
pub struct AnimatedDecoratedBox {
    decoration: BoxDecoration,
    position: DecorationPosition,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedDecoratedBox {
    /// Move toward `decoration` with a 200 ms ease-in-out transition.
    #[track_caller]
    pub fn new(decoration: BoxDecoration) -> Self {
        Self {
            decoration,
            position: DecorationPosition::Background,
            motion: MotionSpec::default(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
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
}

impl MotionBuilder for AnimatedDecoratedBox {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedDecoratedBox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedDecoratedBox")
            .field("decoration", &self.decoration)
            .field("position", &self.position)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// Owns the run, as a track or as the progress between two decorations.
#[derive(Debug)]
pub struct AnimatedDecoratedBoxState {
    motion: SentMotion<DecorationTrack>,
}

impl StatefulView for AnimatedDecoratedBox {
    type State = AnimatedDecoratedBoxState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let decoration = self.decoration.clone();
        AnimatedDecoratedBoxState {
            motion: SentMotion::new("AnimatedDecoratedBox", decoration, &self.motion, ctx),
        }
    }
}

impl ViewState<AnimatedDecoratedBox> for AnimatedDecoratedBoxState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.motion.bind(ctx);
    }

    fn build(&self, view: &AnimatedDecoratedBox, _ctx: &dyn BuildContext) -> impl IntoView {
        MovingDecorationView {
            source: self.motion.source(),
            track: self.motion.track(),
            position: view.position,
            child: view.child.clone(),
        }
    }

    fn did_update_view(&mut self, _old: &AnimatedDecoratedBox, new_view: &AnimatedDecoratedBox) {
        (self.motion).retarget(new_view.decoration.clone(), &new_view.motion);
    }

    fn dispose(&mut self) {
        self.motion.dispose();
    }
}

/// The render object over a decoration that a state moves.
#[derive(Clone)]
pub(crate) struct MovingDecorationView {
    pub(crate) source: Rc<dyn Animation<BoxDecoration>>,
    /// The motion the raster side draws in place of the source, which holds the decoration it rests at.
    pub(crate) track: Option<DecorationTrack>,
    pub(crate) position: DecorationPosition,
    pub(crate) child: Child,
}

impl std::fmt::Debug for MovingDecorationView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MovingDecorationView")
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for MovingDecorationView {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedDecoratedBox;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedDecoratedBox>,
    ) -> RenderAnimatedDecoratedBox {
        RenderAnimatedDecoratedBox::new(Rc::clone(&self.source))
            .with_track(self.track.clone())
            .with_position(self.position)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(MovingDecorationView);
