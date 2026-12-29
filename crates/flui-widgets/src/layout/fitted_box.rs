//! [`FittedBox`] — scales and positions its child within itself per a [`BoxFit`].

use flui_foundation::CreationSite;
use flui_objects::RenderFittedBox;
use flui_painting::BoxFit;
use flui_painting::paint::Clip;
use flui_painting::{Alignment, AlignmentGeometry};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

use crate::Directionality;

/// Scales and positions its child within itself according to a [`BoxFit`].
///
/// Backed by `RenderFittedBox`. Defaults: `BoxFit::Contain`,
/// `Alignment::CENTER`, `Clip::None`.
#[derive(Clone, Debug)]
pub struct FittedBox {
    fit: BoxFit,
    alignment: AlignmentGeometry,
    clip: Clip,
    child: Child,
    site: CreationSite,
}

impl Default for FittedBox {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl FittedBox {
    /// A `FittedBox` with the default fit (`Contain` / centered / no clip).
    #[track_caller]
    pub fn new() -> Self {
        Self {
            fit: BoxFit::Contain,
            alignment: Alignment::CENTER.into(),
            clip: Clip::None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set how the child is inscribed into the available space.
    #[must_use]
    pub fn fit(mut self, fit: BoxFit) -> Self {
        self.fit = fit;
        self
    }

    /// Set how the scaled child is aligned within the box: an [`Alignment`] is
    /// absolute, an [`AlignmentDirectional`](flui_painting::AlignmentDirectional)
    /// resolves against the ambient [`Directionality`].
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// Set the clip behavior applied when the fit crops the child. Semantics
    /// and the input regions are cut where paint is.
    #[must_use]
    pub fn clip(mut self, clip: Clip) -> Self {
        self.clip = clip;
        self
    }

    /// Set the fitted child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for FittedBox {
    type Protocol = BoxProtocol;
    type Render = RenderFittedBox;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderFittedBox>,
    ) -> RenderFittedBox {
        RenderFittedBox::new(
            self.fit,
            Directionality::resolve_alignment(ctx, self.alignment),
            self.clip,
        )
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(FittedBox, site = site);
