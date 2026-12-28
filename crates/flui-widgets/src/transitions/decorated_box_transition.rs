//! [`DecoratedBoxTransition`] — paints a [`BoxDecoration`] read off an
//! [`Animation`] around its child.

use flui_foundation::CreationSite;
use std::rc::Rc;

use flui_animation::Animation;
use flui_objects::{DecorationPosition, RenderAnimatedDecoratedBox};
use flui_painting::styling::BoxDecoration;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Paints the [`BoxDecoration`] an [`Animation`] currently holds behind (or,
/// with [`foreground`](Self::foreground), over) its child.
///
/// Backed by `RenderAnimatedDecoratedBox`, which listens to `decoration`
/// itself: a tick repaints this node without relaying out or rebuilding the
/// element tree. A `Tween<BoxDecoration>` interpolates color, border,
/// corner radius, shadows and gradient together; a field set on one end only
/// fades in or out.
///
/// ```no_run
/// # use std::{rc::Rc, time::Duration};
/// # use flui_animation::{Animatable, AnimationController, Tween};
/// # use flui_painting::styling::Color;
/// # use flui_painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration};
/// # use flui_widgets::{DecoratedBoxTransition, Text};
/// let controller = AnimationController::builder(Duration::from_millis(300)).build();
/// let tween = Tween::new(
///     BoxDecoration::with_color(Color::WHITE),
///     BoxDecoration::with_color(Color::BLACK)
///         .set_border_radius(Some(BorderRadius::circular(12.0))),
/// );
/// let decoration = Rc::new(tween.animate(Rc::new(controller.clone())));
/// let card = DecoratedBoxTransition::new(decoration, Text::new("hi"));
/// controller.forward(); // the card darkens and rounds its corners
/// ```
#[derive(Clone)]
pub struct DecoratedBoxTransition {
    decoration: Rc<dyn Animation<BoxDecoration>>,
    position: DecorationPosition,
    child: Child,
    site: CreationSite,
}

impl DecoratedBoxTransition {
    /// A decoration transition driven by `decoration`, painted behind
    /// `child`.
    #[track_caller]
    pub fn new(decoration: Rc<dyn Animation<BoxDecoration>>, child: impl IntoView) -> Self {
        Self {
            decoration,
            position: DecorationPosition::Background,
            child: Child::some(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// Paints the decoration over the child instead of behind it.
    #[must_use]
    pub fn foreground(mut self) -> Self {
        self.position = DecorationPosition::Foreground;
        self
    }
}

impl std::fmt::Debug for DecoratedBoxTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecoratedBoxTransition")
            .field("decoration", &self.decoration.value())
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for DecoratedBoxTransition {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedDecoratedBox;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedDecoratedBox>,
    ) -> RenderAnimatedDecoratedBox {
        RenderAnimatedDecoratedBox::new(Rc::clone(&self.decoration)).with_position(self.position)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(DecoratedBoxTransition, site = site);
