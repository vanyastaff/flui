//! [`OverflowBar`] — its children in a row when they fit the width, else in a column.

use std::fmt;

use flui_foundation::{CreationSite, TextDirection};
use flui_objects::{MainAxisAlignment, OverflowBarAlignment, RenderOverflowBar, VerticalDirection};
use flui_rendering::protocol::BoxProtocol;
use flui_view::BoxedView;
use flui_view::ViewSeq;

use crate::Directionality;
use crate::support::generic_render_view_element;

/// Lays its children out in a row when the row, with [`spacing`](Self::spacing) between each
/// two children, fits the width it is given, and otherwise in a column of the same children,
/// with [`overflow_spacing`](Self::overflow_spacing) between each two.
///
/// The row is as wide as its children unless an [`alignment`](Self::alignment) is set, which
/// makes it as wide as it may be, except under an unbounded width, where it keeps its own; each
/// child is centred on the tallest. The column is as wide as the bar may be and places each
/// child across it by
/// [`overflow_alignment`](Self::overflow_alignment), its first child at the top or, with
/// [`overflow_direction`](Self::overflow_direction) `Up`, at the bottom. The ambient
/// [`Directionality`] mirrors both: a right-to-left row starts at the right, and `Start` and
/// `End` name the reading edges.
///
/// A dialog's action buttons are the usual children: side by side while they fit, stacked when
/// a narrow window or a large text scale makes the row too wide.
///
/// The children take no flex parent data: an [`Expanded`](crate::Expanded), a
/// [`Flexible`](crate::Flexible) or a [`Spacer`](crate::Spacer) under an `OverflowBar` is
/// refused when it is mounted, in every build profile.
///
/// # Example
///
/// ```no_run
/// # use flui_view::{BoxedView, IntoView, ViewExt};
/// # use flui_widgets::prelude::*;
/// # use flui_objects::OverflowBarAlignment;
/// # use flui_widgets::OverflowBar;
/// # let _ = {
/// OverflowBar::new((Text::new("Cancel"), Text::new("Discard draft")))
///     .spacing(8.0)
///     .overflow_alignment(OverflowBarAlignment::End)
/// # };
/// ```
#[derive(Clone)]
pub struct OverflowBar<C = Vec<BoxedView>> {
    spacing: f64,
    alignment: Option<MainAxisAlignment>,
    overflow_spacing: f64,
    overflow_alignment: OverflowBarAlignment,
    overflow_direction: VerticalDirection,
    children: C,
    site: CreationSite,
}

impl<C> OverflowBar<C> {
    /// A bar of `children` with no spacing, a row as wide as its children, and a column that
    /// starts at the top and at the reading edge.
    #[track_caller]
    pub fn new(children: C) -> Self {
        Self {
            spacing: 0.0,
            alignment: None,
            overflow_spacing: 0.0,
            overflow_alignment: OverflowBarAlignment::Start,
            overflow_direction: VerticalDirection::Down,
            children,
            site: CreationSite::here(),
        }
    }

    /// The gap between two children of the row, in logical pixels (0 by default). A negative
    /// or non-finite gap is taken as 0.
    #[must_use]
    pub fn spacing(mut self, spacing: f64) -> Self {
        self.spacing = spacing;
        self
    }

    /// How the row places its children. Setting one makes the row as wide as the bar may be,
    /// except under an unbounded width, where it stays as wide as its children; without one
    /// the row is as wide as its children and starts at the reading edge.
    #[must_use]
    pub fn alignment(mut self, alignment: MainAxisAlignment) -> Self {
        self.alignment = Some(alignment);
        self
    }

    /// The gap between two children of the column, in logical pixels (0 by default). A
    /// negative or non-finite gap is taken as 0.
    #[must_use]
    pub fn overflow_spacing(mut self, overflow_spacing: f64) -> Self {
        self.overflow_spacing = overflow_spacing;
        self
    }

    /// Where each child of the column sits across the width (`Start` by default).
    #[must_use]
    pub fn overflow_alignment(mut self, overflow_alignment: OverflowBarAlignment) -> Self {
        self.overflow_alignment = overflow_alignment;
        self
    }

    /// Which end of the column the first child takes: the top with `Down`, the default, and the
    /// bottom with `Up`.
    #[must_use]
    pub fn overflow_direction(mut self, overflow_direction: VerticalDirection) -> Self {
        self.overflow_direction = overflow_direction;
        self
    }

    fn render_object(&self, text_direction: TextDirection) -> RenderOverflowBar {
        RenderOverflowBar::new()
            .with_spacing(self.spacing)
            .with_alignment(self.alignment)
            .with_overflow_spacing(self.overflow_spacing)
            .with_overflow_alignment(self.overflow_alignment)
            .with_overflow_direction(self.overflow_direction)
            .with_text_direction(text_direction)
    }
}

impl<C: ViewSeq> fmt::Debug for OverflowBar<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OverflowBar")
            .field("spacing", &self.spacing)
            .field("alignment", &self.alignment)
            .field("overflow_spacing", &self.overflow_spacing)
            .field("overflow_alignment", &self.overflow_alignment)
            .field("overflow_direction", &self.overflow_direction)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> flui_view::RenderView for OverflowBar<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type RenderObject = RenderOverflowBar;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> RenderOverflowBar {
        self.render_object(Directionality::of_render_object(ctx))
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut RenderOverflowBar,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object
            .update_configuration(self.render_object(Directionality::of_render_object(ctx)))
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(OverflowBar, site = site);
