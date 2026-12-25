//! [`SliverOpacity`] — fades a sliver child within a scroll viewport.

use flui_foundation::CreationSite;
use flui_objects::RenderOpacity;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Makes a **sliver** child partially transparent inside a
/// [`Viewport`](crate::Viewport).
///
/// `opacity` is clamped to `0.0..=1.0`. At `0.0` the child's semantics are
/// left out, unless [`always_include_semantics`](Self::always_include_semantics)
/// keeps them.
#[derive(Clone, Debug)]
pub struct SliverOpacity {
    opacity: f64,
    always_include_semantics: bool,
    child: Child,
    site: CreationSite,
}

impl SliverOpacity {
    /// Create a `SliverOpacity` with the given opacity (clamped to `0.0..=1.0`).
    #[track_caller]
    pub fn new(opacity: f64) -> Self {
        Self {
            opacity,
            always_include_semantics: false,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Publish the child's semantics at opacity `0.0` as well, so assistive
    /// technology still reaches a sliver that is invisible on screen. Off by
    /// default.
    #[must_use]
    pub fn always_include_semantics(mut self, include: bool) -> Self {
        self.always_include_semantics = include;
        self
    }

    /// Set the faded sliver child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for SliverOpacity {
    type Protocol = SliverProtocol;
    type Render = RenderOpacity;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderOpacity>,
    ) -> RenderOpacity {
        RenderOpacity::new(self.opacity)
            .with_always_include_semantics(self.always_include_semantics)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverOpacity, site = site);
