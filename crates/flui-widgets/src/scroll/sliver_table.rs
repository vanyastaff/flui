//! [`SliverTable`]: a table whose rows are lazy children of the page's viewport (ADR-0538).

mod row;
mod width_record;

use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::TrackSize;
use flui_painting::styling::TableBorder;
use flui_painting::typography::TextBaseline;
use flui_rendering::parent_data::TableCellVerticalAlignment;
use flui_view::element::{SliverFixedExtentList, SliverList, SliverVariedExtentList};
use flui_view::prelude::*;

use self::row::{Columns, Place, RowOfTable};
use self::width_record::{MeasuredBy, WidthRecord};
use super::{ItemExtentDelegate, ItemExtentDimensions, PinnedHeaderSliver, SliverMainAxisGroup};
use crate::anchored_box::AnchoredSliver;
use crate::interaction::Listener;
use crate::layout::TableRow;

/// A table whose rows are built as the page's viewport reaches them.
///
/// It is a sliver, among the others of a [`CustomScrollView`](crate::CustomScrollView): the page
/// scrolls, and not the table inside it. A frame costs the rows near the window, however many the
/// data has. Take [`Table`](crate::Table) for a table that is content, a handful of rows sized by
/// all of them.
///
/// Column 0 sits against the start edge of the ambient [`Directionality`](crate::Directionality).
///
/// # Column widths
///
/// A [`TrackSize::Intrinsic`] column is as wide as the widest of the header's cell and the cells of
/// the first window of rows. Once a window of rows was shown, or all there are, the columns are
/// closed: a row that scrolls in, a filter or a sort moves no column, and a later wider cell is laid
/// out at the width its column has.
///
/// The columns are measured again when their sizes, the ambient text style, text scale, font
/// weight, locale or text direction change, and when [`measured_by`](Self::measured_by) does.
///
/// # Rows
///
/// A row that carries a [`key`](TableRow::key) keeps its state while it stays near the window. A row
/// whose cells do not match the columns in number is squared up, with a warning in the log.
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_widgets::{CustomScrollView, RowExtent, SliverTable};
/// let orders = std::rc::Rc::new(vec![("1001", "Paid"), ("1002", "Sent")]);
/// let row = |order: &str, state: &str| {
///     TableRow::new(vec![Text::new(order).boxed(), Text::new(state).boxed()])
/// };
/// let table = SliverTable::new(
///     [TrackSize::Intrinsic { flex: None }, TrackSize::Flex(1.0)],
///     RowExtent::fixed(48.0),
///     orders.len(),
///     move |index| {
///         let (order, state) = orders[index];
///         row(order, state)
///     },
/// )
/// .header(row("Order", "State"));
/// let _page = CustomScrollView::new((table,));
/// ```
#[derive(Clone, StatefulView)]
pub struct SliverTable {
    columns: Rc<[TrackSize]>,
    row_extent: RowExtent,
    row_count: usize,
    row: Rc<dyn Fn(usize) -> TableRow>,
    header: Option<TableRow>,
    measured_by: Option<Rc<dyn MeasuredBy>>,
    vertical_alignment: TableCellVerticalAlignment,
    text_baseline: Option<TextBaseline>,
    border: Option<TableBorder>,
    #[view(site)]
    site: CreationSite,
}

/// How tall the rows of a [`SliverTable`] are.
///
/// An extent that is not finite and positive fails the layout of the table's rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowExtent(Extent);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Extent {
    Fixed(f64),
    Content { estimate: f64 },
}

impl RowExtent {
    /// Every row is `extent` tall.
    #[must_use]
    pub const fn fixed(extent: f64) -> Self {
        Self(Extent::Fixed(extent))
    }

    /// Each row is as tall as its tallest cell; a row not built yet counts as `estimate`.
    #[must_use]
    pub const fn content(estimate: f64) -> Self {
        Self(Extent::Content { estimate })
    }
}

impl SliverTable {
    /// `row_count` rows of `row_extent` under `columns`. `row` builds the row at an index below the
    /// count.
    #[track_caller]
    pub fn new(
        columns: impl IntoIterator<Item = TrackSize>,
        row_extent: RowExtent,
        row_count: usize,
        row: impl Fn(usize) -> TableRow + 'static,
    ) -> Self {
        Self {
            columns: columns.into_iter().collect::<Rc<[TrackSize]>>(),
            row_extent,
            row_count,
            row: Rc::new(row),
            header: None,
            measured_by: None,
            vertical_alignment: TableCellVerticalAlignment::Top,
            text_baseline: None,
            border: None,
            site: CreationSite::here(),
        }
    }

    /// Builder: the header row, which stays at the leading edge while a row of the table shows. The
    /// rows pass under it, so give it a [`decoration`](TableRow::decoration) that covers them.
    #[must_use]
    pub fn header(mut self, row: TableRow) -> Self {
        self.header = Some(row);
        self
    }

    /// Builder: what the cells are styled by, or the version of the data. The columns are measured
    /// again when the value is not equal to the one before.
    #[must_use]
    pub fn measured_by(mut self, inputs: impl PartialEq + 'static) -> Self {
        self.measured_by = Some(Rc::new(inputs));
        self
    }

    /// Builder: the vertical alignment of the cells with no [`TableCell`](crate::TableCell) of their
    /// own.
    #[must_use]
    pub fn vertical_alignment(mut self, alignment: TableCellVerticalAlignment) -> Self {
        self.vertical_alignment = alignment;
        self
    }

    /// Builder: the baseline that `TableCellVerticalAlignment::Baseline` cells align by. Without one
    /// they stand at the top.
    #[must_use]
    pub fn text_baseline(mut self, baseline: TextBaseline) -> Self {
        self.text_baseline = Some(baseline);
        self
    }

    /// Builder: the border of the whole table. The line under the header stays under it while it is
    /// at the leading edge.
    #[must_use]
    pub fn border(mut self, border: TableBorder) -> Self {
        self.border = Some(border);
        self
    }

    /// The sliver of the data rows.
    fn rows(&self, columns: &Columns) -> BoxedView {
        let (columns, row) = (columns.clone(), Rc::clone(&self.row));
        let (rows, under_header) = (self.row_count, self.header.is_some());
        let build = Rc::new(move |index: usize| {
            let place = Place::Data {
                index,
                rows,
                under_header,
            };
            (index < rows).then(|| RowOfTable::new(&columns, row(index), place).boxed())
        });
        match self.row_extent.0 {
            Extent::Fixed(extent) if is_row_extent(extent) => {
                SliverFixedExtentList::new(extent, rows, build).boxed()
            }
            Extent::Content { estimate } if is_row_extent(estimate) => {
                SliverList::new(rows, estimate, build).boxed()
            }
            // The sliver that asks for each extent answers one that is none with an error of its
            // layout.
            Extent::Fixed(_) | Extent::Content { .. } => {
                SliverVariedExtentList::new(rows, Rc::new(NoExtent), build).boxed()
            }
        }
    }
}

fn is_row_extent(extent: f64) -> bool {
    extent.is_finite() && extent > 0.0
}

/// The extents of a table whose [`RowExtent`] is none.
#[derive(Debug)]
struct NoExtent;

impl ItemExtentDelegate for NoExtent {
    fn extent(&self, _index: usize, _dimensions: &ItemExtentDimensions) -> f64 {
        f64::NAN
    }

    fn should_relayout(&self, _old: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

impl fmt::Debug for SliverTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverTable")
            .field("columns", &self.columns)
            .field("row_extent", &self.row_extent)
            .field("row_count", &self.row_count)
            .field("header", &self.header)
            .finish_non_exhaustive()
    }
}

impl StatefulView for SliverTable {
    type State = SliverTableState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SliverTableState {
            widths: WidthRecord::new(ctx.pipeline_owner(), ctx.post_frame_handle()),
        }
    }
}

/// The state of a [`SliverTable`]: the content widths its rows share.
pub struct SliverTableState {
    widths: WidthRecord,
}

impl fmt::Debug for SliverTableState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverTableState").finish_non_exhaustive()
    }
}

impl ViewState<SliverTable> for SliverTableState {
    fn build(&self, view: &SliverTable, ctx: &dyn BuildContext) -> impl IntoView {
        let columns = Columns {
            sizes: Rc::clone(&view.columns),
            content: self
                .widths
                .content(&view.columns, view.measured_by.as_ref(), ctx),
            vertical_alignment: view.vertical_alignment,
            text_baseline: view.text_baseline,
            border: view.border,
        };
        let mut slivers = Vec::with_capacity(2);
        if let Some(header) = view.header.clone() {
            let place = Place::Header {
                rows: view.row_count,
            };
            let header = RowOfTable::new(&columns, header, place);
            // A tap beside its cells does not reach the row that has scrolled under it.
            let header = Listener::new()
                .behavior(HitTestBehavior::Opaque)
                .child(header);
            slivers.push(PinnedHeaderSliver::new(header).boxed());
        }
        slivers.push(AnchoredSliver::new(self.widths.rows(), view.rows(&columns)).boxed());
        SliverMainAxisGroup::new(slivers)
    }
}
