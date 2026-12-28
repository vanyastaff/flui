//! [`FadeTransition`] — animates its child's opacity without rebuilding its child.

use flui_foundation::CreationSite;
use flui_view::LifecycleContext;
use std::rc::Rc;

use flui_animation::{Animation, ProxyAnimation};
use flui_objects::RenderAnimatedOpacity;
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::{BuildContext, StatefulView};
use flui_view::{Child, IntoView, RenderObjectContext, RenderView, ViewState, impl_render_view};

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
#[derive(Clone, StatefulView)]
pub struct FadeTransition {
    opacity: std::rc::Rc<dyn Animation<f64>>,
    child: Child,
    always_include_semantics: bool,
    #[view(site)]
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

#[derive(Debug)]
/// State that keeps the render object's animation proxy stable across view updates.
pub struct FadeTransitionState {
    proxy: ProxyAnimation<f64>,
    opacity: std::rc::Rc<dyn Animation<f64>>,
    child: Child,
}

impl ViewState<FadeTransition> for FadeTransitionState {
    fn build(&self, view: &FadeTransition, _ctx: &dyn BuildContext) -> impl IntoView {
        FadeTransitionRenderView {
            proxy: self.proxy.clone(),
            child: self.child.clone(),
            always_include_semantics: view.always_include_semantics,
        }
    }

    fn did_update_view(&mut self, _old_view: &FadeTransition, new_view: &FadeTransition) {
        self.child = new_view.child.clone();
        if !Rc::ptr_eq(&self.opacity, &new_view.opacity) {
            self.opacity = Rc::clone(&new_view.opacity);
            self.proxy.set_parent(Rc::clone(&new_view.opacity));
        }
    }
}

impl StatefulView for FadeTransition {
    type State = FadeTransitionState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        FadeTransitionState {
            proxy: ProxyAnimation::new(Rc::clone(&self.opacity)),
            opacity: Rc::clone(&self.opacity),
            child: self.child.clone(),
        }
    }
}

#[derive(Clone)]
struct FadeTransitionRenderView {
    proxy: ProxyAnimation<f64>,
    child: Child,
    always_include_semantics: bool,
}

impl std::fmt::Debug for FadeTransitionRenderView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FadeTransitionRenderView")
            .finish_non_exhaustive()
    }
}

impl RenderView for FadeTransitionRenderView {
    type Protocol = BoxProtocol;
    type RenderObject = RenderAnimatedOpacity;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderAnimatedOpacity::new(self.proxy.clone(), self.always_include_semantics)
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_always_include_semantics(self.always_include_semantics)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(FadeTransitionRenderView);
