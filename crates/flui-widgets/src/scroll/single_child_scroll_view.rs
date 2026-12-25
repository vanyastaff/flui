//! [`SingleChildScrollView`] — makes a single child scrollable along one axis.

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_objects::RenderSingleChildViewport;
use flui_rendering::constraints::AxisDirection;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::view::ScrollPosition;
use flui_view::prelude::StatelessView;
use flui_view::{BuildContext, Child, IntoView, RenderView, ViewExt, impl_render_view};

use crate::localization::axis_direction_from_axis_reverse_and_directionality;
use crate::scroll::{ScrollView, ScrollViewConfig, Scrollable};

/// A box that lets its single child be larger than the available space along
/// its scroll axis, and scrolls it.
///
/// Composes a [`Scrollable`] over a viewport that holds the child as a box:
/// the child is laid out unbounded on the scroll axis and the viewport clips
/// the overflow. Drag, fling, wheel, keys and assistive scroll actions move it;
/// its controller, axis, `reverse` and gesture policy are the [`ScrollView`]
/// builders.
///
/// Its size is its child's, as far as its parent allows, on both axes: under
/// loose constraints it is no larger than its content, and on an axis its
/// parent leaves unbounded (as the row of a [`ListView`](crate::ListView), a
/// child of a [`Column`](crate::Column)) it is as large as its content.
///
/// `AxisDirection` is resolved as follows: a horizontal axis reads the
/// ambient [`Directionality`](crate::Directionality) (`RightToLeft` under an
/// RTL ancestor, defaulting to `LeftToRight` with no ancestor), and
/// [`ScrollView::reverse`] flips whichever base direction that resolves to —
/// including the vertical axis, which never consults `Directionality` itself.
///
/// # Example
///
/// ```rust
/// use flui_widgets::{ScrollController, ScrollView, SingleChildScrollView, SizedBox};
///
/// let controller = ScrollController::new();
/// let view = SingleChildScrollView::new()
///     .controller(controller)
///     .child(SizedBox::new(300.0, 1400.0));
/// ```
#[derive(Clone, Debug, StatelessView)]
pub struct SingleChildScrollView {
    config: ScrollViewConfig,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl Default for SingleChildScrollView {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl SingleChildScrollView {
    /// A vertical scroll view with no child yet.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            config: ScrollViewConfig::default(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the scrollable child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ScrollView for SingleChildScrollView {
    fn scroll_config_mut(&mut self) -> &mut ScrollViewConfig {
        &mut self.config
    }
}

impl StatelessView for SingleChildScrollView {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let axis_direction = axis_direction_from_axis_reverse_and_directionality(
            ctx,
            self.config.scroll_direction,
            self.config.reverse,
        );
        let child = self.child.clone();
        Scrollable::with_config(
            self.config.clone(),
            Rc::new(move |position: ScrollPosition| {
                SingleChildViewport {
                    axis_direction,
                    position,
                    child: child.clone(),
                }
                .boxed()
            }),
        )
    }
}

/// The window of a [`SingleChildScrollView`] into its child, at the offset of
/// the position it is given: passive, like [`Viewport`](crate::Viewport).
#[derive(Clone, Debug)]
struct SingleChildViewport {
    axis_direction: AxisDirection,
    position: ScrollPosition,
    child: Child,
}

impl RenderView for SingleChildViewport {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSingleChildViewport<ScrollPosition>;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSingleChildViewport::with_offset(self.axis_direction, self.position.clone())
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut impact = render_object.set_axis_direction(self.axis_direction);
        // Only on an identity change: the position's writer moves it, and a
        // pushed pixel value would overwrite a drag in progress.
        if !render_object.offset().ptr_eq(&self.position) {
            impact |= render_object.set_offset(self.position.clone());
        }
        impact
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SingleChildViewport);
