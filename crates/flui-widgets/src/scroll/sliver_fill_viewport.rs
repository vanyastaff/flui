//! [`SliverFillViewport`] — a sliver that sizes each box child to a fraction of
//! the viewport's main-axis extent.

use std::fmt;

use flui_foundation::CreationSite;
use flui_objects::RenderSliverFillViewport;
use flui_rendering::protocol::SliverProtocol;
use flui_view::BoxedView;
use flui_view::ViewSeq;

use crate::__private::generic_render_view_element;

/// A sliver that sizes each of its eagerly-attached box children to
/// `viewport_fraction × viewport_main_axis_extent`.
///
/// [`new`](Self::new) takes the fraction, and there is no default. At `1.0`
/// each child fills exactly one full viewport page, making this the backing
/// primitive for page-view style layouts. A smaller fraction (e.g. `0.9`)
/// lets the adjacent children show at the edges.
///
/// Backed by `RenderSliverFillViewport`. Lives inside a
/// [`Viewport`](crate::Viewport).
///
/// The widget is eager: all children are attached up-front, with no lazy child
/// delegate.
///
/// # Panics
///
/// [`new`](Self::new) panics unless `viewport_fraction` is greater than zero.
///
/// Generic over `C: ViewSeq` of box child views.
#[derive(Clone)]
pub struct SliverFillViewport<C = Vec<BoxedView>> {
    viewport_fraction: f64,
    children: C,
    site: CreationSite,
}

impl<C> SliverFillViewport<C> {
    /// A fill-viewport sliver where each child occupies `viewport_fraction`
    /// of the viewport's main-axis extent.
    ///
    /// # Panics
    ///
    /// Panics unless `viewport_fraction` is greater than zero, so a NaN
    /// fraction panics too.
    #[track_caller]
    pub fn new(viewport_fraction: f64, children: C) -> Self {
        assert!(
            viewport_fraction > 0.0,
            "viewport_fraction must be greater than zero (got {viewport_fraction})"
        );
        Self {
            viewport_fraction,
            children,
            site: CreationSite::here(),
        }
    }
}

impl<C: ViewSeq> fmt::Debug for SliverFillViewport<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverFillViewport")
            .field("viewport_fraction", &self.viewport_fraction)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> flui_view::RenderView for SliverFillViewport<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverFillViewport;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSliverFillViewport::new(self.viewport_fraction)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut impact = flui_rendering::RenderUpdateImpact::NONE;
        impact |= render_object.set_viewport_fraction(self.viewport_fraction);
        impact
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(SliverFillViewport, site = site);
