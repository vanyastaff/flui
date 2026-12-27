//! [`Grid`] and [`GridCell`]: children laid out on a grid of column and row tracks over
//! `RenderGrid`.

use std::fmt;

use flui_foundation::CreationSite;
use flui_objects::{GridParentData, RenderGrid, TrackSize};
use flui_painting::paint::Clip;
use flui_painting::{AlignmentDirectional, AlignmentGeometry};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{BoxedView, IntoView, ParentDataView, ViewExt, ViewSeq, impl_parent_data_view};

use crate::Directionality;
use crate::support::generic_render_view_element;

/// Lays its children out on a grid of column and row tracks, each sized by a [`TrackSize`]: a
/// fixed length, a share of the free room, the content's size, a fraction of the room left
/// after the gaps (two halves fill the grid with its gap), or the larger or smaller of two of
/// those.
///
/// A child wrapped in a [`GridCell`] that names a column or a row starts at that cell and may
/// span several tracks; the other children take the next free cells in row order. A cell named
/// past the declared tracks adds tracks of the [`implicit_track`](Self::implicit_track) size.
/// Two children whose cells overlap are a layout error: layer children inside one cell with a
/// [`Stack`](crate::Stack).
///
/// Columns are sized first, from the children's intrinsic widths, then rows, from their
/// intrinsic heights at the column widths. A flex track shares the room left after the other
/// tracks and the gaps, and keeps no floor for its content; `TrackSize::Intrinsic { flex:
/// Some(..) }` is a flex track that does. A flex track on an axis the parent leaves unbounded
/// (a grid in a vertical scroll view, for a flex row) is a layout error.
///
/// Column 0 sits against the start edge of the ambient [`Directionality`]. Reading, focus and
/// paint order are the children's order, whatever cells they name.
///
/// Defaults: no declared tracks, implicit tracks sized to their content, no gaps, children at
/// the top start of their cells, and `Clip::HardEdge` for children that lie outside the grid.
///
/// # Example
///
/// ```no_run
/// # use flui_view::{BoxedView, IntoView, ViewExt};
/// # use flui_widgets::prelude::*;
/// # use flui_objects::TrackSize;
/// # use flui_widgets::{Grid, GridCell};
/// # let _ = {
/// Grid::new((
///     GridCell::new(Text::new("Title")).column_span(2),
///     Text::new("Name"),
///     Text::new("Ada"),
/// ))
/// .columns(vec![TrackSize::Intrinsic { flex: None }, TrackSize::Flex(1.0)])
/// .gap(8.0)
/// # };
/// ```
#[derive(Clone)]
pub struct Grid<C = Vec<BoxedView>> {
    children: C,
    columns: Vec<TrackSize>,
    rows: Vec<TrackSize>,
    implicit_track: TrackSize,
    column_gap: f64,
    row_gap: f64,
    alignment: AlignmentGeometry,
    clip_behavior: Clip,
    site: CreationSite,
}

impl<C> Grid<C> {
    /// A grid of `children`, with the defaults the type documents.
    #[track_caller]
    pub fn new(children: C) -> Self {
        Self {
            children,
            columns: Vec::new(),
            rows: Vec::new(),
            implicit_track: TrackSize::Intrinsic { flex: None },
            column_gap: 0.0,
            row_gap: 0.0,
            alignment: AlignmentGeometry::Directional(AlignmentDirectional::TOP_START),
            clip_behavior: Clip::HardEdge,
            site: CreationSite::here(),
        }
    }

    /// The declared column tracks, from the start edge.
    #[must_use]
    pub fn columns(mut self, columns: Vec<TrackSize>) -> Self {
        self.columns = columns;
        self
    }

    /// The declared row tracks, from the top.
    #[must_use]
    pub fn rows(mut self, rows: Vec<TrackSize>) -> Self {
        self.rows = rows;
        self
    }

    /// The size of each track a child adds past the declared ones (content-sized by default).
    #[must_use]
    pub fn implicit_track(mut self, track: TrackSize) -> Self {
        self.implicit_track = track;
        self
    }

    /// The gap between neighbouring tracks on both axes, in logical pixels. A gap that is
    /// negative or not finite is zero.
    #[must_use]
    pub fn gap(mut self, gap: f64) -> Self {
        self.column_gap = gap;
        self.row_gap = gap;
        self
    }

    /// The gap between neighbouring columns.
    #[must_use]
    pub fn column_gap(mut self, gap: f64) -> Self {
        self.column_gap = gap;
        self
    }

    /// The gap between neighbouring rows.
    #[must_use]
    pub fn row_gap(mut self, gap: f64) -> Self {
        self.row_gap = gap;
        self
    }

    /// The alignment of a child in its cell when its [`GridCell`] names none. An
    /// [`AlignmentDirectional`] follows the ambient [`Directionality`].
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        let alignment: AlignmentGeometry = alignment.into();
        self.alignment = alignment;
        self
    }

    /// How children that lie outside the grid are clipped (`Clip::HardEdge` by default).
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }
}

impl<C: ViewSeq> fmt::Debug for Grid<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grid")
            .field("children", &self.children.len())
            .field("columns", &self.columns)
            .field("rows", &self.rows)
            .field("column_gap", &self.column_gap)
            .field("row_gap", &self.row_gap)
            .finish_non_exhaustive()
    }
}

impl<C> flui_view::RenderView for Grid<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type RenderObject = RenderGrid;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> RenderGrid {
        RenderGrid::new()
            .with_columns(self.columns.clone())
            .with_rows(self.rows.clone())
            .with_implicit_track(self.implicit_track.clone())
            .with_column_gap(self.column_gap)
            .with_row_gap(self.row_gap)
            .with_alignment(self.alignment)
            .with_clip_behavior(self.clip_behavior)
            .with_text_direction(Directionality::of_render_object(ctx))
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut RenderGrid,
    ) -> flui_rendering::RenderUpdateImpact {
        let mut impact = render_object.set_columns(self.columns.clone());
        impact |= render_object.set_rows(self.rows.clone());
        impact |= render_object.set_implicit_track(self.implicit_track.clone());
        impact |= render_object.set_column_gap(self.column_gap);
        impact |= render_object.set_row_gap(self.row_gap);
        impact |= render_object.set_alignment(self.alignment);
        impact |= render_object.set_clip_behavior(self.clip_behavior);
        impact |= render_object.set_text_direction(Directionality::of_render_object(ctx));
        impact
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(Grid, site = site);

/// Places its child in a [`Grid`]: the cell it starts in, how many tracks it spans and how it
/// is aligned in its cell.
///
/// A cell that names only a column starts in row 0, and one that names only a row starts in
/// column 0; one that names neither is placed by the grid in the next free cells. A span of 0
/// spans one track.
#[derive(Clone, Debug)]
pub struct GridCell {
    data: GridParentData,
    child: BoxedView,
    site: CreationSite,
}

impl GridCell {
    /// Wraps `child`, placed by the grid, spanning one track on each axis.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            data: GridParentData::new(),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Starts the child at `column` (0-based, from the start edge).
    #[must_use]
    pub fn column(mut self, column: usize) -> Self {
        self.data = self.data.column(column);
        self
    }

    /// Starts the child at `row` (0-based).
    #[must_use]
    pub fn row(mut self, row: usize) -> Self {
        self.data = self.data.row(row);
        self
    }

    /// Spans `span` columns.
    #[must_use]
    pub fn column_span(mut self, span: usize) -> Self {
        self.data = self.data.column_span(span);
        self
    }

    /// Spans `span` rows.
    #[must_use]
    pub fn row_span(mut self, span: usize) -> Self {
        self.data = self.data.row_span(span);
        self
    }

    /// Aligns the child in its cell by `alignment` in place of the grid's.
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        let alignment: AlignmentGeometry = alignment.into();
        self.data = self.data.alignment(alignment);
        self
    }
}

impl ParentDataView for GridCell {
    type ParentData = GridParentData;

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn create_parent_data(&self) -> GridParentData {
        self.data
    }

    fn apply_parent_data(
        &self,
        parent_data: &mut GridParentData,
    ) -> flui_rendering::RenderUpdateImpact {
        // Every field is the view's: the grid stores the child's offset apart from its parent
        // data.
        if *parent_data == self.data {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        *parent_data = self.data;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    fn debug_type_name(&self) -> &'static str {
        "GridCell"
    }

    fn typical_ancestor_description(&self) -> &'static str {
        "Grid"
    }
}

impl_parent_data_view!(GridCell, site = site);
