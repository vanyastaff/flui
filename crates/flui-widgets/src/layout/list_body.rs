//! [`ListBody`]: its children one after another, each as wide as the body.

use std::fmt;

use flui_foundation::geometry::Axis;
use flui_foundation::{CreationSite, TextDirection};
use flui_objects::{CrossAxisAlignment, MainAxisSize, RenderFlex, VerticalDirection};
use flui_rendering::constraints::AxisDirection;
use flui_rendering::protocol::BoxProtocol;
use flui_view::BoxedView;
use flui_view::{ConfiguredView, RenderObjectContext, ViewSeq};

use crate::generic_render_view::generic_render_view_element;
use crate::localization::{Directionality, resolve_horizontal_axis_direction};

/// Lays its children out one after another along an axis, each as long as it needs and stretched
/// across the body.
///
/// It is the flex a scrolling view holds: a [`Column`](crate::Column) or a [`Row`](crate::Row) as long
/// as its children, with [`CrossAxisAlignment::Stretch`]. It is made for a parent without an end along
/// the axis and with an end across it; without one across it the children keep their own width.
///
/// A horizontal body begins at the reading edge of the ambient [`Directionality`], a vertical one at
/// the top; [`reverse`](Self::reverse) begins it at the other end.
#[derive(Clone)]
pub struct ListBody<C = Vec<BoxedView>> {
    main_axis: Axis,
    reverse: bool,
    children: C,
    site: CreationSite,
}

impl<C> ListBody<C> {
    /// Creates a vertical top-to-bottom list body with the given children.
    #[track_caller]
    pub fn new(children: C) -> Self {
        Self {
            main_axis: Axis::Vertical,
            reverse: false,
            children,
            site: CreationSite::here(),
        }
    }

    /// The main axis along which children are placed.
    #[must_use]
    pub fn main_axis(mut self, axis: Axis) -> Self {
        self.main_axis = axis;
        self
    }

    /// Whether children are placed in the reverse direction for the main axis.
    #[must_use]
    pub fn reverse(mut self, reverse: bool) -> Self {
        self.reverse = reverse;
        self
    }
}

impl<C: ViewSeq> fmt::Debug for ListBody<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListBody")
            .field("main_axis", &self.main_axis)
            .field("reverse", &self.reverse)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> ConfiguredView for ListBody<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type Render = RenderFlex;

    fn configure(&self, ctx: &RenderObjectContext<'_>, _: Option<&RenderFlex>) -> RenderFlex {
        // A vertical body does not read the direction, which would build it again at each change of it.
        let flex = match self.main_axis {
            Axis::Horizontal => {
                let ambient = Directionality::of_render_object(ctx);
                RenderFlex::row().with_text_direction(
                    match resolve_horizontal_axis_direction(ambient, self.reverse) {
                        AxisDirection::RightToLeft => TextDirection::Rtl,
                        _ => TextDirection::Ltr,
                    },
                )
            }
            Axis::Vertical if self.reverse => {
                RenderFlex::column().with_vertical_direction(VerticalDirection::Up)
            }
            Axis::Vertical => RenderFlex::column(),
        };
        flex.with_main_axis_size(MainAxisSize::Min)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(ListBody, site = site);
