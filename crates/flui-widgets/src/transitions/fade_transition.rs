//! [`FadeTransition`] — animates its child's opacity without rebuilding its child.

use flui_foundation::CreationSite;
use std::rc::Rc;

use flui_animation::Animation;
use flui_objects::RenderAnimatedOpacity;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Fades its child in and out as an [`Animation<f64>`] (the opacity) changes.
///
/// Backed by `RenderAnimatedOpacity`. The render object listens to `opacity` directly,
/// so a tick marks its layer or a paint without rebuilding the element tree.
/// `0.0` is fully transparent, `1.0` fully opaque; the child is always laid out.
///
/// ```no_run
/// # use std::{rc::Rc, time::Duration};
/// # use flui_animation::{Animatable, AnimationController, Tween};
/// # use flui_widgets::{FadeTransition, Text};
/// let controller = AnimationController::builder(Duration::from_millis(300)).build();
/// let fade = FadeTransition::new(Rc::new(controller.clone())).child(Text::new("hi"));
/// controller.forward(); // each frame re-reads the opacity into the child
/// ```
#[derive(Clone)]
pub struct FadeTransition {
    opacity: std::rc::Rc<dyn Animation<f64>>,
    child: Child,
    always_include_semantics: bool,
    site: CreationSite,
}

impl FadeTransition {
    /// A fade driven by `opacity`, with no child yet.
    #[track_caller]
    pub fn new(opacity: std::rc::Rc<dyn Animation<f64>>) -> Self {
        Self {
            opacity,
            child: Child::empty(),
            always_include_semantics: false,
            site: CreationSite::here(),
        }
    }

    /// Sets the child the transition animates.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// Whether the child stays in the semantics tree while fully transparent; the default
    /// is `false`, which leaves an invisible child out.
    #[must_use]
    pub fn always_include_semantics(mut self, include: bool) -> Self {
        self.always_include_semantics = include;
        self
    }
}

impl std::fmt::Debug for FadeTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FadeTransition")
            .field("opacity", &self.opacity.value())
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for FadeTransition {
    type Protocol = BoxProtocol;
    type Render = RenderAnimatedOpacity;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedOpacity>,
    ) -> RenderAnimatedOpacity {
        RenderAnimatedOpacity::new(Rc::clone(&self.opacity))
            .with_always_include_semantics(self.always_include_semantics)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(FadeTransition, site = site);
