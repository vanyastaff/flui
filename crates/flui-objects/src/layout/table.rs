//! [`RenderTable`] lays its children out in rows of cells, under columns that all rows share.

use std::num::NonZeroUsize;
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Offset, Rect, Size};
use flui_foundation::inspect::{DebugField, Fields, Inspect, Value};
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions, TableBorder};
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{
    BoxLayout, End, Hooks, Kid, Kids, KidsOf, Laid, LaidOutNode, LayoutContext, Limit, Many,
    Render, RenderConfig, Room, Runs, Watched,
};
use flui_rendering::parent_data::{TableCellParentData, TableCellVerticalAlignment};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::TextBaseline;
use flui_rendering::{RenderError, RenderResult};
use flui_semantics::{SemanticsConfiguration, SemanticsRole};
use smallvec::SmallVec;

use super::column_content::{ColumnContent, ContentWidths, shared_extent};
use super::cross_extent::CrossExtent;
use super::tracks::{self, TrackExtents, TrackSize};
use crate::decoration_paint::paint_decoration;

/// How many cells of a row are laid out without an allocation.
const INLINE_CELLS: usize = 16;

/// Lays its children out in rows of as many cells as it has columns, one row under another.
///
/// The width of each column is decided by its [`TrackSize`], as one that every row has. A row is as
/// high as the cells that measure it: a [`TableCellVerticalAlignment::Fill`] cell does not, and takes
/// the height of its row, while an [`IntrinsicHeight`](TableCellVerticalAlignment::IntrinsicHeight) one
/// is asked for its height first and then takes that of the row. The first column is at the right in
/// text that is read from there. Children past the last full row are not shown.
///
/// Several tables may share their columns by a [`ColumnContent`], so that tables of one row each line
/// up (ADR-0538 §3).
///
/// The table has the line of text that the [`Baseline`](TableCellVerticalAlignment::Baseline) cells of
/// its first row stand on, where it names a [text baseline](Self::with_text_baseline) and the row has
/// such a cell.
///
/// ```
/// use flui_foundation::geometry::{Offset, Size};
/// use flui_objects::{RenderColoredBox, RenderTable, TrackSize};
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::testing::{Probe, RenderTester, box_node};
///
/// let columns = [TrackSize::Fixed(40.0), TrackSize::Flex(1.0)];
/// let run = RenderTester::mount(
///     box_node(Mounted::new(RenderTable::new(columns)))
///         .child(box_node(RenderColoredBox::red(10.0, 20.0)))
///         .child(box_node(RenderColoredBox::blue(10.0, 30.0)))
///         .child(box_node(RenderColoredBox::red(10.0, 20.0)))
///         .child(box_node(RenderColoredBox::blue(10.0, 20.0)).label("last")),
/// )
/// .with_size(Size::new(100.0, 100.0))
/// .run_frame();
/// assert_eq!(run.offset(run.id("last")), Offset::new(40.0, 30.0));
/// ```
#[derive(Debug, Clone, RenderConfig)]
#[keeps(TableLines)]
pub struct RenderTable {
    /// Of each column, the first one first.
    #[affects(layout)]
    columns: Rc<[TrackSize]>,
    #[affects(layout)]
    vertical_alignment: TableCellVerticalAlignment,
    #[affects(layout)]
    text_baseline: Option<TextBaseline>,
    #[affects(layout)]
    text_direction: TextDirection,
    /// The widths of the content that the columns have together with other tables.
    #[affects(layout)]
    shared_content: Option<Watched<ColumnContent>>,
    /// It takes no room.
    #[affects(paint)]
    border: Option<TableBorder>,
    #[affects(paint)]
    line_above: bool,
    #[affects(paint)]
    line_below: bool,
    #[affects(paint)]
    row_decorations: Vec<Option<BoxDecoration>>,
    /// Which row of a longer table the one row is, counted from one.
    #[affects(semantics)]
    row_index: Option<NonZeroUsize>,
}

impl RenderTable {
    /// A table of `columns` whose cells stand at the top of their rows, without a border.
    #[must_use]
    pub fn new(columns: impl Into<Rc<[TrackSize]>>) -> Self {
        Self {
            columns: columns.into(),
            vertical_alignment: TableCellVerticalAlignment::Top,
            text_baseline: None,
            text_direction: TextDirection::Ltr,
            shared_content: None,
            border: None,
            line_above: false,
            line_below: false,
            row_decorations: Vec::new(),
            row_index: None,
        }
    }

    /// The same table, with a cell that names no alignment of its own put in its row by `alignment`.
    #[must_use]
    pub const fn with_vertical_alignment(mut self, alignment: TableCellVerticalAlignment) -> Self {
        self.vertical_alignment = alignment;
        self
    }

    /// The same table, whose [`Baseline`](TableCellVerticalAlignment::Baseline) cells stand on one line
    /// of the kind `baseline`. Without one they stand at the top.
    #[must_use]
    pub const fn with_text_baseline(mut self, baseline: Option<TextBaseline>) -> Self {
        self.text_baseline = baseline;
        self
    }

    /// The same table in text of `direction`.
    #[must_use]
    pub const fn with_text_direction(mut self, direction: TextDirection) -> Self {
        self.text_direction = direction;
        self
    }

    /// The same table, with columns as wide as the content of every table that shares `content`.
    ///
    /// A table of one row that shares its columns is as high as its room asks: it is one row of a
    /// larger table, whose rows have a height of their own.
    #[must_use]
    pub fn with_shared_content(mut self, content: Option<ColumnContent>) -> Self {
        self.shared_content = content.map(Watched::new);
        self
    }

    /// The same table, with `border` drawn over its cells. It takes no room.
    #[must_use]
    pub const fn with_border(mut self, border: Option<TableBorder>) -> Self {
        self.border = border;
        self
    }

    /// The same table, where a row of another table comes before the first row, after the last, or both:
    /// the border's line between rows is then drawn on that edge too.
    #[must_use]
    pub const fn with_rows_around(mut self, above: bool, below: bool) -> Self {
        self.line_above = above;
        self.line_below = below;
        self
    }

    /// The same table, with the decoration of each row drawn under its cells.
    #[must_use]
    pub fn with_row_decorations(mut self, row_decorations: Vec<Option<BoxDecoration>>) -> Self {
        self.row_decorations = row_decorations;
        self
    }

    /// The same table, said to be the row `index`, counted from one, of a longer one. It is a `Row` in
    /// the semantics tree then, under the node that says which table; a table that is not told so has no
    /// node of its own.
    #[must_use]
    pub const fn with_row_index(mut self, index: Option<NonZeroUsize>) -> Self {
        self.row_index = index;
        self
    }

    /// The number of columns.
    #[must_use]
    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    /// The border, if there is one.
    #[must_use]
    pub const fn border(&self) -> Option<&TableBorder> {
        self.border.as_ref()
    }

    /// The width of each column in `room`, and what the `cells` of this table alone ask of a shared
    /// column.
    fn widths_in(
        &self,
        room: Room,
        cells: &Kids<'_, TableCellParentData>,
        rows: usize,
    ) -> RenderResult<(TrackExtents, ContentWidths)> {
        let shared = self.shared_content.as_ref().map(Watched::source);
        let mut measured = ContentWidths::default();
        let mut content_width = |column: usize, end: End| {
            if let Some(content) = shared.filter(|content| !content.is_open()) {
                return Ok(content.width(column, end));
            }
            let mut widest = 0.0_f64;
            for row in 0..rows {
                if let Some(cell) = cells.peek(column + row * self.columns.len()) {
                    let width = cell.ask(Room::OPEN.asking(Axis::Horizontal, end))?.width;
                    widest = widest.max(match shared {
                        Some(_) => shared_extent(width),
                        None => width,
                    });
                }
            }
            Ok(shared.map_or(widest, |content| {
                measured.widen(column, end, widest);
                content.width(column, end).max(widest)
            }))
        };
        let columns = self.columns.iter();
        let widths = match room.limit(Axis::Horizontal) {
            Limit::Content(end) => tracks::unbounded_extents(columns, end, &mut content_width)?,
            limit => {
                let most = match limit {
                    Limit::At(most) => most,
                    Limit::Open | Limit::Content(_) => f64::INFINITY,
                };
                let least = room.least(Axis::Horizontal);
                tracks::resolve(columns, 0.0, least, most, &mut content_width)?
            }
        };
        if !widths.iter().sum::<f64>().is_finite() {
            return Err(RenderError::contract_violation(
                "RenderTable",
                "its columns sum past the largest finite length",
            ));
        }
        Ok((widths, measured))
    }

    /// Where each of the columns of `widths` starts, and where the last one to the right ends.
    fn starts_of(&self, widths: &[f64]) -> (TrackExtents, f64) {
        let mut starts: TrackExtents = smallvec::smallvec![0.0; widths.len()];
        let mut at = 0.0;
        for position in 0..widths.len() {
            let column = if self.text_direction.is_rtl() {
                widths.len() - 1 - position
            } else {
                position
            };
            starts[column] = at;
            at += widths[column];
        }
        (starts, at)
    }

    /// Lays out `cells`, those of one row, under the columns of `widths` that begin at `starts`, `top`
    /// below the top of the table. The row is at least `least` high. Answers how high, and how far below
    /// `top` its line is.
    fn lay_row_out<'p>(
        &self,
        cells: impl Iterator<Item = Kid<'p, TableCellParentData>>,
        widths: &[f64],
        starts: &[f64],
        top: f64,
        least: f64,
    ) -> RenderResult<LaidRow> {
        let mut across = CrossExtent::default();
        across.take(least, None);
        let mut row: SmallVec<[Cell<'p>; INLINE_CELLS]> = SmallVec::with_capacity(widths.len());
        for (cell, &width) in cells.zip(widths) {
            let own_room = Room::OPEN.give(Axis::Horizontal, width..=width);
            let alignment = cell.data().vertical_alignment;
            let alignment = alignment.unwrap_or(self.vertical_alignment);
            row.push(match (alignment, self.text_baseline) {
                (TableCellVerticalAlignment::Fill, _) => Cell::Fills(cell),
                (TableCellVerticalAlignment::IntrinsicHeight, _) => {
                    across.take(cell.ask(own_room)?.height, None);
                    Cell::Fills(cell)
                }
                (TableCellVerticalAlignment::Baseline, Some(kind)) => {
                    let cell = cell.layout(own_room)?;
                    let height = cell.size().height;
                    // A cell with no line of text (a swatch, an image) stands on the line of its row
                    // with its bottom edge, as an inline box does (CSS 2.2 §17.5.3).
                    let line = cell.line(kind)?.filter(|line| line.is_finite());
                    let line = line.unwrap_or(height);
                    across.take(height, Some(line));
                    Cell::OnLine(cell, line)
                }
                (TableCellVerticalAlignment::Top | TableCellVerticalAlignment::Baseline, _) => {
                    measured(cell.layout(own_room)?, 0.0, &mut across)
                }
                (TableCellVerticalAlignment::Middle, _) => {
                    measured(cell.layout(own_room)?, 0.5, &mut across)
                }
                (TableCellVerticalAlignment::Bottom, _) => {
                    measured(cell.layout(own_room)?, 1.0, &mut across)
                }
            });
        }
        let height = across.extent();
        let line = across.baseline();
        let mut holds_cells = true;
        for ((cell, &width), &left) in row.into_iter().zip(widths).zip(starts) {
            let (cell, below) = match cell {
                Cell::Fills(cell) => {
                    cell.overlay(Room::tight(Size::new(width, height)), |taken| {
                        holds_cells &= taken.width <= width && taken.height <= height;
                        Offset::new(left, top)
                    })?;
                    continue;
                }
                Cell::Below(cell, share) => {
                    let below = (height - cell.size().height) * share;
                    (cell, below)
                }
                Cell::OnLine(cell, own) => (cell, line.unwrap_or(0.0) - own),
            };
            let below = if below.is_finite() { below } else { 0.0 };
            let taken = cell.size();
            holds_cells &= taken.width <= width && taken.height <= height;
            cell.place(Offset::new(left, top + below));
        }
        Ok(LaidRow {
            height,
            text: line,
            holds_cells,
        })
    }
}

/// A cell of a row whose height is not known yet.
#[derive(Debug)]
enum Cell<'p> {
    /// It takes the height of the row.
    Fills(Kid<'p, TableCellParentData>),
    /// With this share of the height it leaves above it.
    Below(Laid<'p>, f64),
    /// With its line, this far below its top, on that of the row.
    OnLine(Laid<'p>, f64),
}

/// A cell laid out, which its row is at least as high as and which stands with `share` of what is left of
/// that above it.
fn measured<'p>(cell: Laid<'p>, share: f64, across: &mut CrossExtent) -> Cell<'p> {
    across.take(cell.size().height, None);
    Cell::Below(cell, share)
}

/// A row that is laid out.
struct LaidRow {
    height: f64,
    text: Option<f64>,
    holds_cells: bool,
}

/// Where the lines between the rows and the columns of a laid out table are, and the line of text of
/// its first row.
#[derive(Debug)]
pub struct TableLines {
    /// The top of each row, and the bottom of the last.
    rows: SmallVec<[f64; 2]>,
    /// Between each two columns, in the order of the columns.
    columns: SmallVec<[f64; 4]>,
    width: f64,
    text: Option<f64>,
    /// Whether each cell stands inside its row and its column. One whose layout failed keeps the size it had,
    /// which may be past them.
    holds_cells: bool,
}

fn paint(
    laid_out_node: &LaidOutNode<'_, RenderTable>,
    ctx: &mut PaintContext<'_, flui_foundation::Variable>,
) {
    let table = laid_out_node.node;
    let Some(lines) = laid_out_node.kept() else {
        return ctx.paint_children();
    };
    for (row, decoration) in lines.rows.windows(2).zip(&table.row_decorations) {
        if let Some(decoration) = decoration {
            let area = Rect::from_ltrb(0.0, row[0], lines.width, row[1]);
            paint_decoration(
                ctx,
                decoration,
                None,
                area,
                DecorationPaintOptions::default(),
            );
        }
    }
    ctx.paint_children();
    if let Some(border) = &table.border {
        let height = lines.rows.last().copied().unwrap_or(0.0);
        let first = usize::from(!table.line_above);
        let end = lines.rows.len() - usize::from(!table.line_below);
        let between_rows = lines.rows.get(first..end).unwrap_or_default();
        let ratio = ctx.device_pixel_ratio();
        border.paint(
            ctx.canvas(),
            Rect::from_ltrb(0.0, 0.0, lines.width, height),
            between_rows,
            &lines.columns,
            ratio,
        );
    }
}

fn describe(table: &RenderTable, semantics: &mut SemanticsConfiguration) {
    if let Some(index) = table.row_index {
        semantics.set_role(SemanticsRole::Row);
        semantics.set_row_index(index);
        semantics.set_semantics_boundary(true);
        semantics.set_explicit_child_nodes(true);
    }
}

impl Render for RenderTable {
    type Children = Many<BoxProtocol, TableCellParentData>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(paint)
        .kept_line(|lines, _| lines.text)
        .in_runs(|laid_out_node| {
            let lines = laid_out_node.kept().filter(|lines| lines.holds_cells);
            lines.map(|_| Runs {
                along: Axis::Horizontal,
                children_from_far: laid_out_node.node.text_direction.is_rtl(),
                runs_from_far: false,
            })
        })
        .semantics(describe)
        .holds_children();
}

impl BoxLayout for RenderTable {
    fn layout(
        &self,
        room: Room,
        mut cells: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let rows = cells.len().checked_div(self.columns.len()).unwrap_or(0);
        if cells.len() == 0 || self.columns.is_empty() {
            return Ok(room.clamp(Size::ZERO));
        }
        let (widths, measured) = self.widths_in(room, &cells, rows)?;
        let shared = self.shared_content.as_ref().map(Watched::source);
        if let Some(content) = shared {
            content.widen_after(cx, measured)?;
        }
        let (starts, width) = self.starts_of(&widths);
        if room.asks(Axis::Horizontal).is_some() && room.asks(Axis::Vertical).is_none() {
            return Ok(room.clamp(Size::new(width, 0.0)));
        }
        let least = if shared.is_some() && rows == 1 {
            room.least(Axis::Vertical)
        } else {
            0.0
        };

        let mut lines = TableLines {
            rows: SmallVec::with_capacity(rows + 1),
            // The edge at 0 is that of the table: of its first column, or of its last one in text read
            // from the right.
            columns: match self.text_direction {
                TextDirection::Ltr => &starts[1..],
                TextDirection::Rtl => &starts[..starts.len() - 1],
            }
            .into(),
            width,
            text: None,
            holds_cells: true,
        };
        let mut top = 0.0;
        for row in 0..rows {
            lines.rows.push(top);
            let of_row = cells.by_ref().take(widths.len());
            let laid = self.lay_row_out(of_row, &widths, &starts, top, least)?;
            if row == 0 {
                lines.text = laid.text;
            }
            lines.holds_cells &= laid.holds_cells;
            top += laid.height;
        }
        lines.rows.push(top);
        cx.keep(lines);
        Ok(room.clamp(Size::new(width, top)))
    }
}

impl Inspect for RenderTable {
    fn kind(&self) -> &'static str {
        "RenderTable"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("column_count", &self.columns.len());
        #[expect(
            deprecated,
            reason = "TrackSize carries fractions and nested widths, with no single typed value"
        )]
        out.value("columns", Value::Debug(DebugField::new(&self.columns)));
        out.field("vertical_alignment", &self.vertical_alignment);
        out.field("has_border", &self.border.is_some());
        out.field("line_above", &self.line_above);
        out.field("line_below", &self.line_below);
        out.field("shares_columns", &self.shared_content.is_some());
    }
}
