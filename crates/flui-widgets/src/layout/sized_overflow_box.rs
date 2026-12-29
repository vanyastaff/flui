//! [`SizedOverflowBox`] — claims a fixed size while letting the child overflow.

use flui_foundation::CreationSite;
use flui_foundation::geometry::Size;
use flui_objects::RenderSizedOverflowBox;
use flui_painting::{Alignment, AlignmentGeometry};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

use crate::Directionality;

/// Claims a specific size for itself while laying its child out under the
/// incoming (parent) constraints, which may allow the child to be a different
/// size and overflow.
///
/// The box's own size is always `constraints.constrain(requested_size)`.  The
/// child is aligned within that slot using `alignment`.
///
/// Backed by [`RenderSizedOverflowBox`].
#[derive(Clone, Debug)]
pub struct SizedOverflowBox {
    alignment: AlignmentGeometry,
    requested_size: Size,
    child: Child,
    site: CreationSite,
}

impl SizedOverflowBox {
    /// Creates the widget with center alignment.
    #[track_caller]
    pub fn new(requested_size: Size) -> Self {
        Self {
            alignment: Alignment::CENTER.into(),
            requested_size,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the alignment of the child within the claimed slot.
    ///
    /// An [`Alignment`] is absolute, an
    /// [`AlignmentDirectional`](flui_painting::AlignmentDirectional) resolves
    /// against the ambient [`Directionality`].
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// Sets the child view.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for SizedOverflowBox {
    type Protocol = BoxProtocol;
    type Render = RenderSizedOverflowBox;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderSizedOverflowBox>,
    ) -> RenderSizedOverflowBox {
        RenderSizedOverflowBox::new(
            Directionality::resolve_alignment(ctx, self.alignment),
            self.requested_size,
        )
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SizedOverflowBox, site = site);
