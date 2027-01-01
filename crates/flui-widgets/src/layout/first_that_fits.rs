//! [`FirstThatFits`]: the first of its children, alternatives in order of preference, that fits.

use std::fmt;

use flui_foundation::CreationSite;
use flui_objects::{FitAxes, RenderFirstThatFits};
use flui_rendering::protocol::BoxProtocol;
use flui_view::BoxedView;
use flui_view::ViewSeq;

use crate::generic_render_view::generic_render_view_element;

/// Shows the first of its children that fits the space it is given, the children being
/// alternatives in order of preference: a navigation bar, else a rail; a toolbar of labelled
/// buttons, else one of icons.
///
/// Each alternative but the last is laid out with the maximum lifted on the
/// [`axes`](Self::axes) (both by default), and fits when its size there is within the maximum
/// it is given. The first that fits is shown at that size, at the top left. When none does, the
/// last is shown, laid out under the constraints as given; it is never measured unbounded.
///
/// Each child is laid out at most once in a layout, and the alternatives after the one shown
/// not at all, so a [`LayoutBuilder`](crate::LayoutBuilder) in an alternative builds once for
/// the constraints it sees. An alternative before the last sees the lifted maximum, not the
/// one this widget is given.
///
/// The alternatives that are not shown stay mounted, so their state survives a change of
/// choice; they are not painted, hit or published to assistive technology.
///
/// An alternative that fills the space it is given (an expanding box) has no finite size once
/// the maximum is lifted, and the layout refuses it as a failure, so it belongs last. A probe
/// whose layout fails, or that is served from an earlier layout that failed, ends the search:
/// the last alternative is shown.
///
/// The intrinsic sizes are the first alternative's.
///
/// # Example
///
/// ```no_run
/// # use flui_view::{BoxedView, IntoView, ViewExt};
/// # use flui_widgets::prelude::*;
/// # use flui_objects::FitAxes;
/// # use flui_widgets::FirstThatFits;
/// # let _ = {
/// FirstThatFits::new((
///     Row::new((Text::new("Reply to all"), Text::new("Forward"), Text::new("Archive"))),
///     Row::new((Text::new("Reply"), Text::new("More"))),
/// ))
/// .axes(FitAxes::Horizontal)
/// # };
/// ```
#[derive(Clone)]
pub struct FirstThatFits<C = Vec<BoxedView>> {
    axes: FitAxes,
    children: C,
    site: CreationSite,
}

impl<C> FirstThatFits<C> {
    /// Alternatives `children`, in order of preference, that must fit on both axes.
    #[track_caller]
    pub fn new(children: C) -> Self {
        Self {
            axes: FitAxes::Both,
            children,
            site: CreationSite::here(),
        }
    }

    /// The axes on which an alternative must fit ([`FitAxes::Both`] by default). On the other
    /// axis an alternative is laid out under the maximum it is given; one that takes more there
    /// is a layout the framework refuses, which ends the search on the last alternative.
    #[must_use]
    pub fn axes(mut self, axes: FitAxes) -> Self {
        self.axes = axes;
        self
    }
}

impl<C: ViewSeq> fmt::Debug for FirstThatFits<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FirstThatFits")
            .field("axes", &self.axes)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> flui_view::RenderView for FirstThatFits<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type RenderObject = RenderFirstThatFits;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> RenderFirstThatFits {
        RenderFirstThatFits::new().with_axes(self.axes)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut RenderFirstThatFits,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_axes(self.axes)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(FirstThatFits, site = site);
