//! [`PositionedTransition`] — moves a [`Stack`](crate::Stack) child's
//! rectangle from an [`Animation<RelativeRect>`].

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::CreationSite;
use flui_foundation::geometry::RelativeRect;
use flui_objects::RenderAnimatedInset;
use flui_painting::paint::Clip;
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, StatelessView};
use flui_view::{
    BoxedView, ConfiguredView, IntoView, RenderObjectContext, ViewExt, impl_render_view,
};

use crate::Positioned;

/// Places a child of a [`Stack`](crate::Stack) at a [`RelativeRect`] (insets
/// from the stack's edges) read off an [`Animation`], as a [`Positioned`]
/// child with all four edges set.
///
/// Must be a direct child of a `Stack`: it fills the stack and insets the
/// child inside a `RenderAnimatedInset`, which listens to `rect` itself, so a
/// tick relays out this node without rebuilding the element tree. The child
/// is laid out tight to the rectangle; insets may be negative, placing it
/// partly outside the stack, where it is clipped as
/// [`clip_behavior`](Self::clip_behavior) says. A non-finite inset, or one
/// whose total with the opposite inset overflows, is ignored and the last
/// admitted rectangle stays.
///
/// ```no_run
/// # use std::{rc::Rc, time::Duration};
/// # use flui_animation::{Animatable, AnimationController, Tween};
/// # use flui_foundation::geometry::RelativeRect;
/// # use flui_view::ViewExt;
/// # use flui_widgets::{PositionedTransition, SizedBox, Stack};
/// # fn card() -> SizedBox { SizedBox::new(100.0, 60.0) }
/// let controller = AnimationController::builder(Duration::from_millis(300)).build();
/// let tween = Tween::new(
///     RelativeRect::from_ltrb(0.0, 0.0, 0.0, 0.0),
///     RelativeRect::from_ltrb(100.0, 200.0, 100.0, 200.0),
/// );
/// let rect = Rc::new(tween.animate(Rc::new(controller.clone())));
/// let stack = Stack::new((PositionedTransition::new(rect, card()).boxed(),));
/// controller.forward(); // the card shrinks toward the middle
/// ```
#[derive(Clone, StatelessView)]
pub struct PositionedTransition {
    rect: Rc<dyn Animation<RelativeRect>>,
    clip_behavior: Clip,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl PositionedTransition {
    /// A positioned transition driven by `rect`, placing `child`.
    #[track_caller]
    pub fn new(rect: Rc<dyn Animation<RelativeRect>>, child: impl IntoView) -> Self {
        Self {
            rect,
            clip_behavior: Clip::HardEdge,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Sets how the child is clipped where its rectangle leaves the stack
    /// (default [`Clip::HardEdge`], a stack's own default). The stack sees
    /// this transition fill it exactly, so the stack's clip never applies;
    /// pass [`Clip::None`] under a stack that does not clip.
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }
}

impl std::fmt::Debug for PositionedTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PositionedTransition")
            .field("rect", &self.rect.value())
            .field("clip_behavior", &self.clip_behavior)
            .finish_non_exhaustive()
    }
}

impl StatelessView for PositionedTransition {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Positioned::fill(InsetView(self.clone()))
    }
}

/// The child of a [`PositionedTransition`] inside the box that fills its stack.
#[derive(Clone, Debug)]
struct InsetView(PositionedTransition);

impl ConfiguredView for InsetView {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedInset;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedInset>,
    ) -> RenderAnimatedInset {
        RenderAnimatedInset::new(Rc::clone(&self.0.rect), self.0.clip_behavior)
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.0.child);
    }
}

impl_render_view!(InsetView);
