//! [`LimitedBox`] — caps its child's size only when the incoming constraint on
//! that axis is unbounded.

use flui_foundation::CreationSite;
use flui_objects::RenderLimitedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Caps the maximum size of its child *only when* the corresponding incoming
/// constraint is unbounded; bounded constraints pass through untouched.
///
/// Backed by `RenderLimitedBox`. `f64::INFINITY` for a dimension means "no cap on that axis".
#[derive(Clone, Debug)]
pub struct LimitedBox {
    max_width: f64,
    max_height: f64,
    child: Child,
    site: CreationSite,
}

impl LimitedBox {
    /// A box capping width/height (use `f64::INFINITY` for "no cap").
    #[track_caller]
    pub fn new(max_width: f64, max_height: f64) -> Self {
        Self {
            max_width,
            max_height,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the capped child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    fn cap(value: f64) -> Option<f64> {
        value.is_finite().then_some(value)
    }
}

impl ConfiguredView for LimitedBox {
    type Protocol = BoxProtocol;
    type Render = RenderLimitedBox;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderLimitedBox>,
    ) -> RenderLimitedBox {
        RenderLimitedBox::new(Self::cap(self.max_width), Self::cap(self.max_height))
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(LimitedBox, site = site);
