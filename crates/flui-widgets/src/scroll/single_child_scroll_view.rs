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
    wraps_first: bool,
    /// See [`SingleChildScrollView::part_of_menu`].
    part_of_menu: bool,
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
            wraps_first: false,
            part_of_menu: false,
            site: CreationSite::here(),
        }
    }

    /// Set the scrollable child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// The lines of a popup menu, which holds the focus and handles the keys itself: see
    /// [`Scrollable::leaves_keys`]. While they fit there is no scroll view to a finger or to
    /// assistive technology.
    #[must_use]
    pub(crate) fn part_of_menu(mut self) -> Self {
        self.part_of_menu = true;
        self
    }

    /// Builder: lays the child out in the room of this view along the scroll axis too, so its text
    /// wraps before anything scrolls. The view scrolls only once the room is less than the least
    /// the child can take, as a table in a box with CSS `overflow-x: auto` does. `false` by
    /// default: the child has no bound along the scroll axis.
    ///
    /// The child is asked for its least intrinsic extent, which a child that has none, such as a
    /// lazy list, cannot answer. While the child fits, a drag along the scroll axis goes to what
    /// encloses this view, and assistive technology hears of no scroll view.
    ///
    /// ```rust
    /// use flui_foundation::geometry::Axis;
    /// use flui_widgets::{ScrollView, SingleChildScrollView, Text};
    ///
    /// let _wide = SingleChildScrollView::new()
    ///     .scroll_direction(Axis::Horizontal)
    ///     .wraps_first(true)
    ///     .child(Text::new("Lines as wide as the window, and none narrower than a word"));
    /// ```
    #[must_use]
    pub fn wraps_first(mut self, wraps_first: bool) -> Self {
        self.wraps_first = wraps_first;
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
        let wraps_first = self.wraps_first;
        Scrollable::with_config(
            self.config.clone(),
            Rc::new(move |position: ScrollPosition| {
                SingleChildViewport {
                    axis_direction,
                    position,
                    child: child.clone(),
                    wraps_first,
                }
                .boxed()
            }),
        )
        .steps_aside_when_it_fits(wraps_first || self.part_of_menu)
        .leaves_keys(self.part_of_menu)
    }
}

/// The window of a [`SingleChildScrollView`] into its child, at the offset of
/// the position it is given: passive, like [`Viewport`](crate::Viewport).
#[derive(Clone, Debug)]
struct SingleChildViewport {
    axis_direction: AxisDirection,
    position: ScrollPosition,
    child: Child,
    wraps_first: bool,
}

impl RenderView for SingleChildViewport {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSingleChildViewport<ScrollPosition>;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        let mut viewport =
            RenderSingleChildViewport::with_offset(self.axis_direction, self.position.clone());
        let _ = viewport.set_wraps_first(self.wraps_first);
        viewport
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut impact = render_object.set_axis_direction(self.axis_direction);
        impact |= render_object.set_wraps_first(self.wraps_first);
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
