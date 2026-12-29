//! [`OverflowBox`] — lays child out under modified constraints.

use flui_foundation::CreationSite;
use flui_objects::{OverflowBoxFit, RenderConstrainedOverflowBox};
use flui_painting::{Alignment, AlignmentGeometry};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

use crate::Directionality;

/// Lays its child out as if it lived in a box with different constraints,
/// potentially allowing the child to overflow the parent's available space.
///
/// Each per-axis constraint (`min_width`, `max_width`, `min_height`,
/// `max_height`) overrides the corresponding incoming value when `Some`;
/// unset axes inherit the parent's value.  The `fit` field controls how
/// this widget reports its own size back to its parent.
///
/// Backed by [`RenderConstrainedOverflowBox`].
#[derive(Clone, Debug)]
pub struct OverflowBox {
    alignment: AlignmentGeometry,
    min_width: Option<f64>,
    max_width: Option<f64>,
    min_height: Option<f64>,
    max_height: Option<f64>,
    fit: OverflowBoxFit,
    child: Child,
    site: CreationSite,
}

impl OverflowBox {
    /// Creates the widget with center alignment, no constraint overrides, and
    /// `OverflowBoxFit::Max` (claims all available parent space).
    #[track_caller]
    pub fn new() -> Self {
        Self {
            alignment: Alignment::CENTER.into(),
            min_width: None,
            max_width: None,
            min_height: None,
            max_height: None,
            fit: OverflowBoxFit::Max,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the alignment of the child within the overflow box.
    ///
    /// An [`Alignment`] is absolute, an
    /// [`AlignmentDirectional`](flui_painting::AlignmentDirectional) resolves
    /// against the ambient [`Directionality`].
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// Overrides the minimum width constraint passed to the child.
    #[must_use]
    pub fn min_width(mut self, min_width: f64) -> Self {
        self.min_width = Some(min_width);
        self
    }

    /// Overrides the maximum width constraint passed to the child.
    #[must_use]
    pub fn max_width(mut self, max_width: f64) -> Self {
        self.max_width = Some(max_width);
        self
    }

    /// Overrides the minimum height constraint passed to the child.
    #[must_use]
    pub fn min_height(mut self, min_height: f64) -> Self {
        self.min_height = Some(min_height);
        self
    }

    /// Overrides the maximum height constraint passed to the child.
    #[must_use]
    pub fn max_height(mut self, max_height: f64) -> Self {
        self.max_height = Some(max_height);
        self
    }

    /// Sets the fit policy (how this widget reports its own size).
    #[must_use]
    pub fn fit(mut self, fit: OverflowBoxFit) -> Self {
        self.fit = fit;
        self
    }

    /// Sets the child view.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl Default for OverflowBox {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl ConfiguredView for OverflowBox {
    type Protocol = BoxProtocol;
    type Render = RenderConstrainedOverflowBox;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderConstrainedOverflowBox>,
    ) -> RenderConstrainedOverflowBox {
        RenderConstrainedOverflowBox::new(
            Directionality::resolve_alignment(ctx, self.alignment),
            self.min_width,
            self.max_width,
            self.min_height,
            self.max_height,
            self.fit,
        )
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(OverflowBox, site = site);
