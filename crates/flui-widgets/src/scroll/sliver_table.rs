//! [`SliverTable`]: a table whose rows are lazy children of the page's viewport (ADR-0538).

mod reveal;
mod row;
mod width_record;

use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::{CreationSite, ValueKey, ViewKey};
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::TrackSize;
use flui_painting::styling::TableBorder;
use flui_painting::typography::TextBaseline;
use flui_rendering::parent_data::TableCellVerticalAlignment;
use flui_semantics::{SemanticsConfiguration, SemanticsRole, SetSize, TableShape};
use flui_view::element::{
    LazyMultiBoxRender, SemanticSetMapping, SliverFixedExtentList, SliverList,
    SliverMultiBoxAdaptor, SliverVariedExtentList,
};
use flui_view::prelude::*;

use self::reveal::RevealedTable;
pub use self::reveal::{RevealAlignment, RevealRowError, SliverTableController};
use self::row::{Columns, Place, RowOfTable};
use self::width_record::{MeasuredBy, WidthRecord, is_by_content};
use super::focusable_sliver::marked;
use super::list_focus::{FocusableList, ListFocusConfig};
use super::{
    ItemExtentDelegate, ItemExtentDimensions, PinnedHeaderSliver, ScrollPositionScope,
    SliverMainAxisGroup, SliverToBoxAdapter,
};
use crate::anchored_box::AnchoredSliver;
use crate::interaction::{ExcludeFocus, Listener, Offstage};
use crate::layout::TableRow;
use crate::semantics::SliverSemantics;

/// Where the row that carries a key is in the data now.
type FindIndex = Rc<dyn Fn(&dyn ViewKey) -> Option<usize>>;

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
/// out at the width its column has. They stay open while a row near the window, the header or a
/// [`widest`](Self::widest) cell holds something whose layout failed.
///
/// The columns are measured again when their sizes, the ambient text style, text scale, font
/// weight, locale or text direction change, and when [`measured_by`](Self::measured_by) does.
///
/// # Rows
///
/// A row that carries a [`key`](TableRow::key) keeps its state while it stays near the window, and
/// [`find_index_by_key`](Self::find_index_by_key) says more about one that the data moves. A row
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
    widest: Option<TableRow>,
    measured_by: Option<Rc<dyn MeasuredBy>>,
    vertical_alignment: TableCellVerticalAlignment,
    text_baseline: Option<TextBaseline>,
    border: Option<TableBorder>,
    find_index_by_key: Option<FindIndex>,
    focusable: bool,
    controller: Option<SliverTableController>,
    semantics_label: Option<Arc<str>>,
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
            widest: None,
            measured_by: None,
            vertical_alignment: TableCellVerticalAlignment::Top,
            text_baseline: None,
            border: None,
            find_index_by_key: None,
            focusable: false,
            controller: None,
            semantics_label: None,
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

    /// Builder: cells measured with the first window of rows and never shown: one cell per column,
    /// each from the row where that column is widest. A page that knows its widest values keeps the
    /// columns from cutting a row that is not in the first window.
    ///
    /// They are measured while the columns are, and their first appearance measures the columns again.
    /// Name the version of the data they come from in
    /// [`measured_by`](Self::measured_by), and other cells are measured when it changes. A table with no
    /// [`TrackSize::Intrinsic`] column builds none of them.
    #[must_use]
    pub fn widest(mut self, cells: TableRow) -> Self {
        self.widest = Some(cells);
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

    /// Builder: where the row that carries a key is in the data now, `None` for one that left. A row
    /// that moves among the rows near the window keeps its state without it. With it, so does one that
    /// moves to where no row was built, if the page shows that place in the same frame. A row that moves
    /// away from the window is dropped with its state.
    #[must_use]
    pub fn find_index_by_key(
        mut self,
        find: impl Fn(&dyn ViewKey) -> Option<usize> + 'static,
    ) -> Self {
        self.find_index_by_key = Some(Rc::new(find));
        self
    }

    /// Builder: whether the keyboard reaches the rows: one Tab stop for all of them, and the arrow
    /// keys, Page Up and Down, Home and End between them. A focused row that scrolls out of the window
    /// keeps its state and the focus. The focus goes to the first focusable cell of a row, or to the row.
    /// A table with no rows is no Tab stop. They are not reached unless told so.
    #[must_use]
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Builder: what takes the page to a row by its index.
    #[must_use]
    pub fn controller(mut self, controller: SliverTableController) -> Self {
        self.controller = Some(controller);
        self
    }

    /// Builder: the name of the table for assistive technology, which is told the number of rows and
    /// columns, and the place of each cell, without it.
    #[must_use]
    pub fn semantics_label(mut self, label: impl Into<Arc<str>>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    /// What the table is to assistive technology: all the rows there are, the built and the others.
    fn configuration(&self) -> SemanticsConfiguration {
        let rows = self
            .row_count
            .checked_add(usize::from(self.header.is_some()));
        let mut configuration = SemanticsConfiguration::new();
        configuration.set_role(SemanticsRole::Table);
        configuration.set_semantics_boundary(true);
        configuration.set_table_shape(TableShape::new(
            rows.map_or(SetSize::Unknown, SetSize::Known),
            SetSize::Known(self.columns.len()),
        ));
        if let Some(label) = &self.semantics_label {
            configuration.set_label(label);
        }
        configuration
    }

    /// `list` as the rows of this table. It is no set of its own: the table counts them.
    fn as_rows<R: LazyMultiBoxRender>(&self, list: SliverMultiBoxAdaptor<R>) -> BoxedView {
        let list = if self.is_focusable() {
            list.map_children(marked)
        } else {
            list
        };
        let list = list.semantics(SemanticSetMapping::none());
        match self.find_index_by_key.clone() {
            Some(find) => list.find_index_by_key(move |key| find(key)).boxed(),
            None => list.boxed(),
        }
    }

    /// Whether the rows are a Tab stop. The list node of an empty list announces a list, which is no
    /// part of a table.
    fn is_focusable(&self) -> bool {
        self.focusable && self.row_count > 0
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
                self.as_rows(SliverFixedExtentList::new(extent, rows, build))
            }
            Extent::Content { estimate } if is_row_extent(estimate) => {
                self.as_rows(SliverList::new(rows, estimate, build))
            }
            // The sliver that asks for each extent answers one that is none with an error of its
            // layout.
            Extent::Fixed(_) | Extent::Content { .. } => {
                self.as_rows(SliverVariedExtentList::new(rows, Rc::new(NoExtent), build))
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
        let widths = WidthRecord::new(ctx.pipeline_owner(), ctx.post_frame_handle());
        let revealed = Rc::new(RevealedTable::new(
            widths.rows(),
            ctx.pipeline_owner(),
            ctx.post_frame_handle(),
        ));
        revealed.set_row_count(self.row_count);
        if let Some(controller) = &self.controller {
            controller.attach(&revealed);
        }
        SliverTableState {
            widths,
            revealed,
            controller: self.controller.clone(),
        }
    }
}

/// The state of a [`SliverTable`]: the content widths its rows share.
pub struct SliverTableState {
    widths: WidthRecord,
    /// What the controller of the table drives.
    revealed: Rc<RevealedTable>,
    /// The controller that was given the table last.
    controller: Option<SliverTableController>,
}

impl fmt::Debug for SliverTableState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverTableState").finish_non_exhaustive()
    }
}

impl ViewState<SliverTable> for SliverTableState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.revealed
            .set_page(ScrollPositionScope::controller_of(ctx));
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.revealed
            .set_page(ScrollPositionScope::controller_of(ctx));
    }

    fn did_update_view(&mut self, _old: &SliverTable, new: &SliverTable) {
        self.revealed.set_row_count(new.row_count);
        if self.controller == new.controller {
            return;
        }
        if let Some(controller) = self.controller.take() {
            controller.detach(&self.revealed);
        }
        self.controller.clone_from(&new.controller);
        if let Some(controller) = &self.controller {
            controller.attach(&self.revealed);
        }
    }

    fn build(&self, view: &SliverTable, ctx: &dyn BuildContext) -> impl IntoView {
        // Measured where a column is as wide as its content, and there alone.
        let widest = view.widest.clone().filter(|_| is_by_content(&view.columns));
        let columns = Columns {
            sizes: Rc::clone(&view.columns),
            content: self.widths.content(
                &view.columns,
                view.measured_by.as_ref(),
                widest.is_some(),
                ctx,
            ),
            vertical_alignment: view.vertical_alignment,
            text_baseline: view.text_baseline,
            border: view.border,
        };
        let mut slivers = Vec::with_capacity(3);
        if let Some(widest) = widest {
            // Laid out at the table's width, for the columns to be measured by.
            let measured = RowOfTable::new(&columns, widest, Place::Measured);
            let hidden = Offstage::new().child(ExcludeFocus::new(measured));
            slivers.push(PartOfTable::new(
                "widest",
                SliverToBoxAdapter::new().child(hidden),
            ));
        }
        if let Some(header) = view.header.clone() {
            let place = Place::Header {
                rows: view.row_count,
            };
            let header = RowOfTable::new(&columns, header, place);
            // A tap beside its cells does not reach the row that has scrolled under it.
            let header = Listener::new()
                .behavior(HitTestBehavior::Opaque)
                .child(header);
            slivers.push(PartOfTable::new("header", PinnedHeaderSliver::new(header)));
        }
        let rows = view.rows(&columns);
        let rows = if view.is_focusable() {
            FocusableList::new(ListFocusConfig::of_sliver(view.row_count), rows).boxed()
        } else {
            rows
        };
        let rows = AnchoredSliver::new(self.widths.rows(), rows);
        slivers.push(PartOfTable::new("rows", rows));
        SliverSemantics::from_configuration(view.configuration())
            .child(SliverMainAxisGroup::new(slivers))
    }

    fn dispose(&mut self) {
        if let Some(controller) = self.controller.take() {
            controller.detach(&self.revealed);
        }
    }
}

/// A sliver of a table by its name, so that it keeps its state when one before it comes or goes.
#[derive(Clone, StatelessView)]
struct PartOfTable {
    #[view(key)]
    name: ValueKey<&'static str>,
    sliver: BoxedView,
}

impl PartOfTable {
    fn new(name: &'static str, sliver: impl IntoView) -> Self {
        Self {
            name: ValueKey::new(name),
            sliver: sliver.into_view().boxed(),
        }
    }
}

impl StatelessView for PartOfTable {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.sliver.clone()
    }
}
