//! [`Center`] — centers its child within itself.

use flui_foundation::CreationSite;
use flui_objects::RenderAlign;
use flui_painting::Alignment;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Centers its child within itself.
///
/// An `Align` fixed to `Alignment::CENTER`. Optionally sizes itself to a multiple of the child's
/// dimensions via `width_factor`/`height_factor`.
#[derive(Clone, Debug)]
pub struct Center {
    width_factor: Option<f64>,
    height_factor: Option<f64>,
    child: Child,
    site: CreationSite,
}

impl Center {
    /// Create a `Center` with no child yet.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            width_factor: None,
            height_factor: None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Size this box to `factor` × the child's width (must be `>= 0`).
    #[must_use]
    pub fn width_factor(mut self, factor: f64) -> Self {
        self.width_factor = Some(factor);
        self
    }

    /// Size this box to `factor` × the child's height (must be `>= 0`).
    #[must_use]
    pub fn height_factor(mut self, factor: f64) -> Self {
        self.height_factor = Some(factor);
        self
    }

    /// Set the centered child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl Default for Center {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl ConfiguredView for Center {
    type Protocol = BoxProtocol;
    type Render = RenderAlign;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAlign>,
    ) -> RenderAlign {
        let mut render_object = RenderAlign::new(Alignment::CENTER);
        if let Some(factor) = self.width_factor {
            render_object = render_object.with_width_factor(factor);
        }
        if let Some(factor) = self.height_factor {
            render_object = render_object.with_height_factor(factor);
        }
        render_object
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(Center, site = site);
