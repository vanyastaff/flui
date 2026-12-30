//! `RenderTable` — variable-arity render object that lays out children in a
//! row-major grid, with per-column width resolution and per-row height sized
//! to the tallest cell.
//!
//! # Design notes
//!
//! - **No null cells / column span.** Every row-major flat-child-list slot is
//!   a real, present child — `column_count` children per row, always.
//!   Sparse cells are out of scope; the widget layer (`Table`/`TableRow`) is
//!   responsible for keeping every row exactly `column_count` cells long.
//! - **Column ordering follows `text_direction`.** `Rtl` places column 0 at the
//!   RIGHT edge. `Ltr` is the default.
//! - **Column widths are tracks.** Each column's [`TrackSize`] is resolved by
//!   the `tracks` module, whose doc states how a fraction, the `Max`/`Min`
//!   combinators and `Intrinsic`'s optional flex are evaluated.
//! - **Several tables can share their columns.** With a [`ColumnContent`] a content column is as
//!   wide as the widest cell measured by any table of the record, so tables of one row each line
//!   up (ADR-0538 §3). Only [`perform_layout`](RenderBox::perform_layout) widens the record.
//! - **`compute_dry_baseline`** reports the first row's baseline without
//!   committing layout — the dry mirror of
//!   [`compute_distance_to_actual_baseline`](RenderTable::compute_distance_to_actual_baseline):
//!   dry column widths, then the max child dry-baseline over row 0's
//!   `Baseline`-aligned cells (driven by the table's `text_baseline`).
//! - **`TableCellVerticalAlignment::IntrinsicHeight`** — measured with
//!   `Top`/`Middle`/`Bottom` so its own content contributes to the row
//!   height, then stretched to the settled height with `Fill`. The contrast
//!   with `Fill` is which pass sees it: a row of only-`Fill` cells has zero
//!   height, a row of only-`IntrinsicHeight` cells is as tall as its tallest
//!   cell and every cell in it ends up that tall.

#[expect(
    clippy::disallowed_types,
    reason = "keys are column indices the application authors"
)]
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::styling::DecorationPaintOptions;
use flui_painting::styling::{BoxDecoration, TableBorder};
use flui_rendering::parent_data::TableCellVerticalAlignment;
use smallvec::SmallVec;

use super::column_content::{ColumnContent, ContentWidths, shared_extent};
use super::cross_extent::CrossExtent;
use super::tracks::{self, IntrinsicQuery, TrackSize};
use crate::decoration_paint::paint_decoration;

use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext,
    },
    parent_data::TableCellParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::{ContentFit, RenderBox, TextBaseline},
};

/// Lays out children in a row-major grid: `column_count` cells per row, with
/// per-column width resolved by [`TrackSize`] and each row's height
/// sized to its tallest cell.
///
/// `row_count` is always derived as `child_count / column_count` — there is
/// no `rows` field, mirroring how `RenderStack`/`RenderFlow` never own their
/// own child-adoption bookkeeping (that machinery lives in FLUI's generic
/// `ElementKind::render_variable` multi-child element).
#[derive(Debug)]
pub struct RenderTable {
    column_count: usize,
    #[expect(
        clippy::disallowed_types,
        reason = "keys are column indices the application authors"
    )]
    column_widths: HashMap<usize, TrackSize>,
    default_column_width: TrackSize,
    default_vertical_alignment: TableCellVerticalAlignment,
    text_baseline: Option<TextBaseline>,
    border: Option<TableBorder>,
    line_above: bool,
    line_below: bool,
    /// Which row of a longer table the one row is, counted from one.
    row_index: Option<NonZeroUsize>,
    row_decorations: Vec<Option<BoxDecoration>>,
    /// The content widths the columns are laid out by together with other tables.
    shared_content: Option<Rc<ColumnContent>>,
    /// The attached node, by which `shared_content` marks this table.
    node: Option<LocalRenderInvalidationHandle>,

    // Cached geometry, rebuilt on every layout — read by `paint`/`hit_test`.
    /// Row top offsets, length `row_count + 1` (the last entry is the
    /// table's total content height).
    row_tops: Vec<f64>,
    /// Spare buffer filled during `perform_layout` and swapped into `row_tops`
    /// only after every cell layout succeeds, keeping `row_tops`,
    /// `interior_column_lefts`, `table_width`, and `baseline_distance`
    /// consistent if a child returns an error or unwinds.
    spare_row_tops: Vec<f64>,
    /// The x of each INTERIOR vertical divider, length `column_count - 1`.
    ///
    /// Kept separately rather than sliced off `column_lefts` at paint time: the
    /// entry to drop is the table's own left edge, which is index 0 under `Ltr`
    /// and the LAST index under `Rtl`. Slicing `[1..]` unconditionally drops a
    /// real divider and adds the table edge as a fake one under `Rtl` -- and
    /// nothing about the resulting picture looks wrong enough to notice.
    interior_column_lefts: Vec<f64>,
    /// Reading direction; decides which edge column 0 sits against.
    text_direction: TextDirection,
    /// Total table width (sum of resolved column widths).
    table_width: f64,
    /// The first row's baseline distance, if the table has a `text_baseline` and the row a
    /// `TableCellVerticalAlignment::Baseline` cell.
    baseline_distance: Option<f64>,
    /// Latches the irregular-grid warning, cleared by a child count that
    /// divides evenly again.
    irregular_grid_warned: bool,
}

impl RenderTable {
    /// Creates a table with `column_count` columns and these defaults:
    /// `default_column_width = Flex(1.0)`, `default_vertical_alignment =
    /// Top`, no border, no row decorations, no explicit text baseline.
    pub fn new(column_count: usize) -> Self {
        Self {
            column_count,
            #[expect(
                clippy::disallowed_types,
                reason = "keys are column indices the application authors"
            )]
            column_widths: HashMap::new(),
            default_column_width: TrackSize::Flex(1.0),
            default_vertical_alignment: TableCellVerticalAlignment::Top,
            text_baseline: None,
            border: None,
            line_above: false,
            line_below: false,
            row_index: None,
            row_decorations: Vec::new(),
            shared_content: None,
            node: None,
            row_tops: vec![0.0],
            spare_row_tops: Vec::new(),
            interior_column_lefts: Vec::new(),
            text_direction: TextDirection::Ltr,
            table_width: 0.0,
            baseline_distance: None,
            irregular_grid_warned: false,
        }
    }

    /// Builder: set per-column width overrides.
    #[must_use]
    #[expect(
        clippy::disallowed_types,
        reason = "keys are column indices the application authors"
    )]
    pub fn with_column_widths(mut self, column_widths: HashMap<usize, TrackSize>) -> Self {
        self.column_widths = column_widths;
        self
    }

    /// Builder: set the width used by columns with no explicit override.
    // Not `const`: `TrackSize` owns `Box`ed combinator variants, so
    // reassigning the field runs a destructor a const context cannot evaluate.
    #[must_use]
    pub fn with_default_column_width(mut self, width: TrackSize) -> Self {
        self.default_column_width = width;
        self
    }

    /// Builder: set the vertical alignment used by cells with no explicit
    /// [`TableCellParentData::vertical_alignment`].
    #[must_use]
    pub const fn with_default_vertical_alignment(
        mut self,
        alignment: TableCellVerticalAlignment,
    ) -> Self {
        self.default_vertical_alignment = alignment;
        self
    }

    /// Builder: set the text baseline used by
    /// `TableCellVerticalAlignment::Baseline` cells.
    #[must_use]
    pub const fn with_text_baseline(mut self, baseline: Option<TextBaseline>) -> Self {
        self.text_baseline = baseline;
        self
    }

    /// Builder: set the table border.
    #[must_use]
    pub const fn with_border(mut self, border: Option<TableBorder>) -> Self {
        self.border = border;
        self
    }

    /// Builder: set per-row background decorations, indexed by row.
    #[must_use]
    pub fn with_row_decorations(mut self, row_decorations: Vec<Option<BoxDecoration>>) -> Self {
        self.row_decorations = row_decorations;
        self
    }

    /// The number of columns.
    #[inline]
    pub const fn column_count(&self) -> usize {
        self.column_count
    }

    /// The vertical alignment used by cells with no explicit override.
    #[inline]
    pub const fn default_vertical_alignment(&self) -> TableCellVerticalAlignment {
        self.default_vertical_alignment
    }

    /// The table border, if any.
    #[inline]
    pub fn border(&self) -> Option<&TableBorder> {
        self.border.as_ref()
    }

    /// The first row's baseline distance from the last layout, if any.
    #[inline]
    pub fn baseline_distance(&self) -> Option<f64> {
        self.baseline_distance
    }

    /// Updates the column count and reports layout when changed.
    pub fn set_column_count(&mut self, column_count: usize) -> flui_rendering::RenderUpdateImpact {
        if self.column_count == column_count {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.column_count = column_count;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the per-column width overrides and reports layout when changed.
    #[expect(
        clippy::disallowed_types,
        reason = "keys are column indices the application authors"
    )]
    pub fn set_column_widths(
        &mut self,
        column_widths: HashMap<usize, TrackSize>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.column_widths == column_widths {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.column_widths = column_widths;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the default column width and reports layout when changed.
    pub fn set_default_column_width(
        &mut self,
        width: TrackSize,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.default_column_width == width {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.default_column_width = width;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the default vertical alignment; the impact is `NONE` when it is
    /// unchanged.
    pub fn set_default_vertical_alignment(
        &mut self,
        alignment: TableCellVerticalAlignment,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.default_vertical_alignment == alignment {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.default_vertical_alignment = alignment;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the text baseline and reports layout when changed.
    pub fn set_text_baseline(
        &mut self,
        baseline: Option<TextBaseline>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.text_baseline == baseline {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.text_baseline = baseline;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Builder: sets the reading direction that decides column ordering.
    #[must_use]
    pub fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = text_direction;
        self
    }

    /// Updates the reading direction, relaying out when it changes.
    pub fn set_text_direction(
        &mut self,
        text_direction: TextDirection,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.text_direction == text_direction {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.text_direction = text_direction;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the table border. A border takes no room, so a change repaints and lays nothing out.
    pub fn set_border(
        &mut self,
        border: Option<TableBorder>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.border == border {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.border = border;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Whether the first row follows a row of another table: the border's `horizontal_inside` is
    /// then drawn on this table's top edge, as between two rows of its own.
    pub fn set_line_above(&mut self, line_above: bool) -> flui_rendering::RenderUpdateImpact {
        if self.line_above == line_above {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.line_above = line_above;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Whether a row of another table follows the last row: the border's `horizontal_inside` is
    /// then drawn on this table's bottom edge.
    pub fn set_line_below(&mut self, line_below: bool) -> flui_rendering::RenderUpdateImpact {
        if self.line_below == line_below {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.line_below = line_below;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Says that this table of one row is the row `index`, counted from one, of a longer one. It is
    /// a `Row` in the semantics tree then, under the node that says which table; a table that is not
    /// told so has no node of its own.
    pub fn set_row_index(
        &mut self,
        index: Option<NonZeroUsize>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.row_index == index {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.row_index = index;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Updates the per-row background decorations. A change repaints and lays nothing out.
    pub fn set_row_decorations(
        &mut self,
        row_decorations: Vec<Option<BoxDecoration>>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.row_decorations == row_decorations {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.row_decorations = row_decorations;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Lays the columns out by `content`, shared with other tables, in place of this table's cells
    /// alone (ADR-0538 §3).
    ///
    /// A table of one row that shares its columns is as tall as the constraints ask: it is one row
    /// of a larger table, whose rows have a height of their own.
    pub fn set_shared_content(
        &mut self,
        content: Option<Rc<ColumnContent>>,
    ) -> flui_rendering::RenderUpdateImpact {
        let same = match (&self.shared_content, &content) {
            (Some(held), Some(new)) => Rc::ptr_eq(held, new),
            (None, None) => true,
            _ => false,
        };
        if same {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.leave_shared_content();
        self.shared_content = content;
        self.join_shared_content();
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    fn join_shared_content(&self) {
        if let (Some(content), Some(node)) = (&self.shared_content, &self.node) {
            content.join(node.clone());
        }
    }

    fn leave_shared_content(&self) {
        if let (Some(content), Some(node)) = (&self.shared_content, &self.node) {
            content.leave(node.id());
        }
    }

    /// The content width of column `x` for `kind`: the widest of this table's cells, or, by a
    /// record shared with other tables, the widest measured for it. The cells of a closed record
    /// are not asked.
    fn content_width(
        &self,
        x: usize,
        row_count: usize,
        kind: IntrinsicQuery,
        measured: Option<&mut ContentWidths>,
        cell_width: &mut impl FnMut(usize, f64, IntrinsicQuery) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<f64> {
        let shared = self.shared_content.as_deref();
        if let Some(content) = shared
            && !content.is_open()
        {
            return Ok(content.width(x, kind));
        }
        let Some(content) = shared else {
            return widest_cell(x, self.column_count, row_count, kind, cell_width);
        };
        let own = widest_cell(
            x,
            self.column_count,
            row_count,
            kind,
            &mut |cell, extent, kind| cell_width(cell, extent, kind).map(shared_extent),
        )?;
        if let Some(measured) = measured {
            measured.widen(x, kind, own);
        }
        Ok(content.width(x, kind).max(own))
    }

    /// The `TrackSize` in effect for column `x` (an explicit override,
    /// or [`Self::default_column_width`]).
    fn column_width_for(&self, x: usize) -> &TrackSize {
        self.column_widths
            .get(&x)
            .unwrap_or(&self.default_column_width)
    }

    /// The column widths for a table between `min_width_constraint` and
    /// `max_width_constraint`, resolved by [`tracks::resolve`].
    ///
    /// Generic over one cell-query closure so `perform_layout`,
    /// `compute_dry_layout`, `compute_dry_baseline` and the nested call inside
    /// `compute_min_intrinsic_height` share one implementation. One closure
    /// discriminated by [`IntrinsicQuery`] rather than one per query kind,
    /// because two closures that each capture the same `&mut ctx` cannot both
    /// be alive as arguments.
    ///
    /// `measured` takes the content widths this table's own cells answer.
    fn compute_column_widths(
        &self,
        row_count: usize,
        min_width_constraint: f64,
        max_width_constraint: f64,
        mut measured: Option<&mut ContentWidths>,
        mut cell_width: impl FnMut(usize, f64, IntrinsicQuery) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<tracks::TrackExtents> {
        let column_count = self.column_count;
        let widths = tracks::resolve(
            (0..column_count).map(|x| self.column_width_for(x)),
            0.0,
            min_width_constraint,
            max_width_constraint,
            |x, kind| {
                self.content_width(x, row_count, kind, measured.as_deref_mut(), &mut cell_width)
            },
        )?;
        let total: f64 = widths.iter().sum();
        if !total.is_finite() {
            return Err(flui_rendering::error::RenderError::contract_violation(
                "RenderTable",
                "its columns sum past the largest finite length",
            ));
        }
        Ok(widths)
    }

    /// The table's intrinsic width for `kind`: the sum of its columns' widths
    /// for unbounded room, by [`tracks::intrinsic_extent`].
    fn intrinsic_width(
        &self,
        row_count: usize,
        kind: IntrinsicQuery,
        mut cell_width: impl FnMut(usize, f64, IntrinsicQuery) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<f64> {
        let column_count = self.column_count;
        tracks::intrinsic_extent(
            (0..column_count).map(|x| self.column_width_for(x)),
            0.0,
            kind,
            |x, kind| self.content_width(x, row_count, kind, None, &mut cell_width),
        )
    }

    /// The height of the rows with columns of `widths`: the measure pass of `perform_layout`, with
    /// each cell's dry layout and dry baseline in place of its layout and baseline.
    fn dry_height(
        &self,
        row_count: usize,
        widths: &[f64],
        cells: &mut impl DryCells,
    ) -> flui_rendering::RenderResult<f64> {
        let mut height = 0.0_f64;
        for y in 0..row_count {
            let mut across = CrossExtent::default();
            for (x, &width) in widths.iter().enumerate() {
                let cell = x + y * self.column_count;
                let constraints = BoxConstraints::tight_for(Some(width), None);
                match cells
                    .alignment(cell)
                    .unwrap_or(self.default_vertical_alignment)
                {
                    TableCellVerticalAlignment::Baseline => {
                        let size = cells.size(cell, constraints)?;
                        let baseline = match self.text_baseline {
                            Some(kind) => {
                                let reported = cells.baseline(cell, constraints, kind)?;
                                Some(baseline_of_cell(reported, size))
                            }
                            None => None,
                        };
                        across.take(size.height, baseline);
                    }
                    TableCellVerticalAlignment::Top
                    | TableCellVerticalAlignment::Middle
                    | TableCellVerticalAlignment::Bottom
                    | TableCellVerticalAlignment::IntrinsicHeight => {
                        across.take(cells.size(cell, constraints)?.height, None);
                    }
                    TableCellVerticalAlignment::Fill => {}
                }
            }
            height += across.extent();
        }
        Ok(height)
    }
}

/// The cells of a table before its layout, asked through the context of a dry layout or of an
/// intrinsic extent.
trait DryCells {
    fn alignment(&self, cell: usize) -> Option<TableCellVerticalAlignment>;

    fn size(
        &mut self,
        cell: usize,
        constraints: BoxConstraints,
    ) -> flui_rendering::RenderResult<Size>;

    fn baseline(
        &mut self,
        cell: usize,
        constraints: BoxConstraints,
        kind: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>>;
}

impl DryCells for BoxDryLayoutContext<'_> {
    fn alignment(&self, cell: usize) -> Option<TableCellVerticalAlignment> {
        self.child_parent_data_as::<TableCellParentData>(cell)?
            .vertical_alignment
    }

    fn size(
        &mut self,
        cell: usize,
        constraints: BoxConstraints,
    ) -> flui_rendering::RenderResult<Size> {
        self.child_dry_layout(cell, constraints)
    }

    fn baseline(
        &mut self,
        cell: usize,
        constraints: BoxConstraints,
        kind: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        self.child_dry_baseline(cell, constraints, kind)
    }
}

impl DryCells for BoxIntrinsicsContext<'_> {
    fn alignment(&self, cell: usize) -> Option<TableCellVerticalAlignment> {
        self.child_parent_data_as::<TableCellParentData>(cell)?
            .vertical_alignment
    }

    fn size(
        &mut self,
        cell: usize,
        constraints: BoxConstraints,
    ) -> flui_rendering::RenderResult<Size> {
        self.child_dry_layout(cell, constraints)
    }

    fn baseline(
        &mut self,
        cell: usize,
        constraints: BoxConstraints,
        kind: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        self.child_dry_baseline(cell, constraints, kind)
    }
}

/// How far down a [`TableCellVerticalAlignment::Baseline`] cell of `size` its baseline is: the one it
/// `reported`, or its bottom edge, where a cell with no line of text (a swatch, an image) stands on
/// the line of its row as an inline box does (CSS 2.2 §17.5.3). Flutter's `RenderTable` counts such a
/// cell from the row's top and then draws it below that line, past the end of its row.
fn baseline_of_cell(reported: Option<f64>, size: Size) -> f64 {
    reported
        .filter(|distance| distance.is_finite())
        .unwrap_or(size.height)
}

/// The largest intrinsic width of `kind` among the `row_count` cells of column `x`, each asked
/// through `cell_width(index, height, kind)` at an unbounded height.
fn widest_cell(
    x: usize,
    column_count: usize,
    row_count: usize,
    kind: IntrinsicQuery,
    cell_width: &mut impl FnMut(usize, f64, IntrinsicQuery) -> flui_rendering::RenderResult<f64>,
) -> flui_rendering::RenderResult<f64> {
    let mut extent = 0.0_f64;
    for y in 0..row_count {
        extent = extent.max(cell_width(x + y * column_count, f64::INFINITY, kind)?);
    }
    Ok(extent)
}

impl flui_foundation::inspect::Inspect for RenderTable {
    fn kind(&self) -> &'static str {
        "RenderTable"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        // `TrackSize` is a recursive enum (`Max`/`Min` box two more), so no single
        // typed value describes it; it stays a counted `Debug` field.
        out.field("column_count", &self.column_count);
        out.field(
            "default_vertical_alignment",
            &self.default_vertical_alignment,
        );
        #[expect(
            deprecated,
            reason = "TrackSize carries fractions and nested widths, with no single typed value"
        )]
        out.value(
            "default_column_width",
            flui_foundation::inspect::Value::Debug(flui_foundation::inspect::Untyped::new(
                &self.default_column_width,
            )),
        );
        out.field("has_border", &self.border.is_some());
        out.field("line_above", &self.line_above);
        out.field("line_below", &self.line_below);
        out.field("shares_columns", &self.shared_content.is_some());
    }
}

impl RenderBox for RenderTable {
    type Arity = Variable;
    type ParentData = TableCellParentData;
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        if let Some(index) = self.row_index {
            config.set_role(flui_semantics::SemanticsRole::Row);
            config.set_row_index(index);
            config.set_semantics_boundary(true);
            config.set_explicit_child_nodes(true);
        }
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.node = Some(handle);
        self.join_shared_content();
    }

    fn detach(&mut self) {
        self.leave_shared_content();
        self.node = None;
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, TableCellParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        let child_count = ctx.child_count();
        let column_count = self.column_count;

        if column_count == 0 || child_count == 0 {
            self.row_tops.clear();
            self.row_tops.push(0.0);
            self.interior_column_lefts.clear();
            self.table_width = 0.0;
            self.baseline_distance = None;
            return Ok(constraints.constrain(Size::ZERO));
        }

        let row_count = child_count / column_count;
        // A caller-supplied grid that does not divide evenly is a
        // configuration gap, not a broken internal invariant, so this warns
        // and degrades rather than panicking — the rule this render object
        // already follows for a baseline alignment with no text baseline. The
        // trailing partial row is not laid out, and `paint` skips exactly the
        // same children, so nothing is drawn at an offset no pass computed.
        if row_count * column_count == child_count {
            self.irregular_grid_warned = false;
        } else if !self.irregular_grid_warned {
            self.irregular_grid_warned = true;
            tracing::warn!(
                child_count,
                column_count,
                laid_out = row_count * column_count,
                "RenderTable: the child count is not a multiple of the column \
             count; the trailing partial row is neither laid out nor \
             painted. Supply every row's full complement of cells."
            );
        }

        let mut measured = ContentWidths::default();
        let widths = self.compute_column_widths(
            row_count,
            constraints.min_width,
            constraints.max_width,
            Some(&mut measured),
            |i, h, kind| match kind {
                IntrinsicQuery::Min => ctx.child_min_intrinsic_width(i, h),
                IntrinsicQuery::Max => ctx.child_max_intrinsic_width(i, h),
            },
        )?;

        if let Some(content) = &self.shared_content {
            content.widen(
                &measured,
                self.node.as_ref().map(LocalRenderInvalidationHandle::id),
            );
        }

        // Column positions, indexed BY COLUMN. Two
        // branches: `Ltr` fills forward from the left edge, `Rtl` fills
        // BACKWARD from the right, so column 0 ends up rightmost.
        let mut column_lefts: SmallVec<[f64; 16]> = smallvec::smallvec![0.0; column_count];
        let table_width = match self.text_direction {
            TextDirection::Ltr => {
                for x in 1..column_count {
                    column_lefts[x] = column_lefts[x - 1] + widths[x - 1];
                }
                column_lefts[column_count - 1] + widths[column_count - 1]
            }
            TextDirection::Rtl => {
                for x in (0..column_count - 1).rev() {
                    column_lefts[x] = column_lefts[x + 1] + widths[x + 1];
                }
                column_lefts[0] + widths[0]
            }
        };

        // Interior dividers: every column edge EXCEPT the table's own left
        // edge, which is index 0 under `Ltr` and the last index under `Rtl`.
        let next_interior = match self.text_direction {
            TextDirection::Ltr => &column_lefts[1..],
            TextDirection::Rtl => &column_lefts[..column_count - 1],
        };

        self.spare_row_tops.clear();
        self.spare_row_tops.reserve(row_count + 1);
        let mut next_baseline_distance = None;
        let mut row_top = 0.0_f64;
        let mut alignments: SmallVec<[TableCellVerticalAlignment; 16]> =
            SmallVec::with_capacity(column_count);
        let mut baselines: SmallVec<[f64; 16]> = SmallVec::with_capacity(column_count);
        let mut cell_sizes: SmallVec<[Size; 16]> = SmallVec::with_capacity(column_count);

        for y in 0..row_count {
            self.spare_row_tops.push(row_top);

            // Resolve each cell's effective alignment once, and stamp `x`/`y`
            // onto its parent data for API/diagnostics —
            // RenderTable's own layout logic never reads them back.
            alignments.clear();
            for x in 0..column_count {
                let idx = x + y * column_count;
                let alignment = ctx
                    .child_parent_data(idx)
                    .and_then(|pd| pd.vertical_alignment)
                    .unwrap_or(self.default_vertical_alignment);
                alignments.push(alignment);
                if let Some(pd) = ctx.child_parent_data_mut(idx) {
                    pd.x = x;
                    pd.y = y;
                }
            }

            // ---- Measure pass -----------------------------------------------
            let mut across = CrossExtent::default();
            if self.shared_content.is_some() && row_count == 1 {
                across.take(constraints.min_height, None);
            }
            baselines.clear();
            baselines.resize(column_count, 0.0);
            cell_sizes.clear();
            cell_sizes.resize(column_count, Size::ZERO);

            for x in 0..column_count {
                let idx = x + y * column_count;
                match alignments[x] {
                    TableCellVerticalAlignment::Baseline => {
                        let cc = BoxConstraints::tight_for(Some(widths[x]), None);
                        let size = ctx.layout_child(idx, cc)?;
                        cell_sizes[x] = size;
                        // Without an explicit `text_baseline` there is no line to
                        // stand on, and the cell is a top-anchored one instead of
                        // an assertion (library code must not panic on a config gap).
                        let baseline = match self.text_baseline {
                            Some(kind) => {
                                let reported = ctx.child_distance_to_actual_baseline(idx, kind)?;
                                let distance = baseline_of_cell(reported, size);
                                baselines[x] = distance;
                                Some(distance)
                            }
                            None => None,
                        };
                        across.take(size.height, baseline);
                    }
                    // `IntrinsicHeight` is measured here, unlike `Fill`:
                    // its own content is part of what makes the row tall,
                    // and the position pass then stretches it to that
                    // height.
                    TableCellVerticalAlignment::Top
                    | TableCellVerticalAlignment::Middle
                    | TableCellVerticalAlignment::Bottom
                    | TableCellVerticalAlignment::IntrinsicHeight => {
                        let cc = BoxConstraints::tight_for(Some(widths[x]), None);
                        let size = ctx.layout_child(idx, cc)?;
                        cell_sizes[x] = size;
                        across.take(size.height, None);
                    }
                    TableCellVerticalAlignment::Fill => {
                        // Not measured here — laid out in the position pass
                        // once `row_height` is final.
                    }
                }
            }

            let row_height = across.extent();
            let line = across.baseline();
            if y == 0 {
                next_baseline_distance = line;
            }

            // ---- Position pass ----------------------------------------------
            for x in 0..column_count {
                let idx = x + y * column_count;
                let left = column_lefts[x];
                let offset = match alignments[x] {
                    TableCellVerticalAlignment::Baseline => {
                        let delta = line.unwrap_or(0.0) - baselines[x];
                        let dy = if delta.is_finite() { delta } else { 0.0 };
                        Offset::new(left, row_top + dy)
                    }
                    TableCellVerticalAlignment::Top => Offset::new(left, row_top),
                    TableCellVerticalAlignment::Middle => {
                        let delta = row_height - cell_sizes[x].height;
                        Offset::new(
                            left,
                            row_top + if delta.is_finite() { delta / 2.0 } else { 0.0 },
                        )
                    }
                    TableCellVerticalAlignment::Bottom => {
                        let delta = row_height - cell_sizes[x].height;
                        Offset::new(left, row_top + if delta.is_finite() { delta } else { 0.0 })
                    }
                    // Both are re-laid-out tight to the settled row height;
                    // they differ only in whether the measure pass above saw
                    // them.
                    TableCellVerticalAlignment::Fill
                    | TableCellVerticalAlignment::IntrinsicHeight => {
                        let cc = BoxConstraints::tight_for(Some(widths[x]), Some(row_height));
                        ctx.layout_child(idx, cc)?;
                        Offset::new(left, row_top)
                    }
                };
                ctx.position_child(idx, offset);
            }

            row_top += row_height;
        }
        self.spare_row_tops.push(row_top);
        std::mem::swap(&mut self.row_tops, &mut self.spare_row_tops);
        self.interior_column_lefts.clear();
        self.interior_column_lefts.extend_from_slice(next_interior);
        self.table_width = table_width;
        self.baseline_distance = next_baseline_distance;

        Ok(constraints.constrain(Size::new(table_width, row_top)))
    }

    fn content_fit(&self, _size: Size) -> ContentFit {
        ContentFit::HoldsChildren
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        let column_count = self.column_count;
        let child_count = ctx.child_count();
        if column_count == 0 || child_count == 0 {
            return Ok(constraints.constrain(Size::ZERO));
        }
        let row_count = child_count / column_count;

        let widths = self.compute_column_widths(
            row_count,
            constraints.min_width,
            constraints.max_width,
            None,
            |i, h, kind| match kind {
                IntrinsicQuery::Min => ctx.child_min_intrinsic_width(i, h),
                IntrinsicQuery::Max => ctx.child_max_intrinsic_width(i, h),
            },
        )?;
        let table_width = widths.iter().copied().fold(0.0, |a, b| a + b);

        let height = self.dry_height(row_count, &widths, ctx)?;
        Ok(constraints.constrain(Size::new(table_width, height)))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let column_count = self.column_count;
        let child_count = ctx.child_count();
        if column_count == 0 || child_count == 0 {
            return Ok(0.0);
        }
        let row_count = child_count / column_count;
        self.intrinsic_width(row_count, IntrinsicQuery::Min, |i, h, kind| match kind {
            IntrinsicQuery::Min => ctx.child_min_intrinsic_width(i, h),
            IntrinsicQuery::Max => ctx.child_max_intrinsic_width(i, h),
        })
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let column_count = self.column_count;
        let child_count = ctx.child_count();
        if column_count == 0 || child_count == 0 {
            return Ok(0.0);
        }
        let row_count = child_count / column_count;
        self.intrinsic_width(row_count, IntrinsicQuery::Max, |i, h, kind| match kind {
            IntrinsicQuery::Min => ctx.child_min_intrinsic_width(i, h),
            IntrinsicQuery::Max => ctx.child_max_intrinsic_width(i, h),
        })
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let column_count = self.column_count;
        let child_count = ctx.child_count();
        if column_count == 0 || child_count == 0 {
            return Ok(0.0);
        }
        let row_count = child_count / column_count;

        // Mirrors `BoxConstraints.tightForFinite(width: width)` — only the
        // width bound feeds `compute_column_widths` (it never reads height).
        let requested_width = width;
        let (min_width, max_width) = if requested_width.is_finite() {
            (requested_width, requested_width)
        } else {
            (0.0, f64::INFINITY)
        };

        let widths =
            self.compute_column_widths(row_count, min_width, max_width, None, |i, h, kind| {
                match kind {
                    IntrinsicQuery::Min => ctx.child_min_intrinsic_width(i, h),
                    IntrinsicQuery::Max => ctx.child_max_intrinsic_width(i, h),
                }
            })?;

        self.dry_height(row_count, &widths, ctx)
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        self.compute_min_intrinsic_height(width, ctx)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        _baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(self.baseline_distance)
    }

    /// Dry equivalent of [`Self::compute_distance_to_actual_baseline`]: the
    /// first row's baseline, computed without committing layout.
    ///
    /// Mirrors the live measure pass (`perform_layout`, the `y == 0` branch
    /// that stores `baseline_distance`): resolve dry column widths, then take
    /// the max child dry-baseline among row 0's `Baseline`-aligned cells. Like
    /// [`Self::compute_distance_to_actual_baseline`], the table's baseline is
    /// driven by its own [`text_baseline`](Self::with_text_baseline) (not the
    /// requested `_baseline`); without one, every baseline cell degrades to a
    /// height contribution and the table reports no baseline. Returns the same
    /// value the committed layout stores, so dry and live agree.
    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        _baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        let column_count = self.column_count;
        let child_count = ctx.child_count();
        if column_count == 0 || child_count == 0 {
            return Ok(None);
        }
        let row_count = child_count / column_count;
        if row_count == 0 {
            return Ok(None);
        }
        // No table text baseline → every `Baseline` cell degrades (the live
        // `childBaseline == null` branch), so the table reports no baseline.
        let Some(text_baseline) = self.text_baseline else {
            return Ok(None);
        };

        // Same dry column-width resolution the live path uses — the dry ctx
        // exposes the identical intrinsic-width probes.
        let widths = self.compute_column_widths(
            row_count,
            constraints.min_width,
            constraints.max_width,
            None,
            |i, h, kind| match kind {
                IntrinsicQuery::Min => ctx.child_min_intrinsic_width(i, h),
                IntrinsicQuery::Max => ctx.child_max_intrinsic_width(i, h),
            },
        )?;

        // First row (indices `0..column_count`): the table baseline is the max
        // dry-baseline over its `Baseline`-aligned cells (the live path's
        // `before_baseline`), or `None` if it has none.
        // Row 0's cells are the flat children `0..column_count`, so the
        // column index doubles as the row-0 child index.
        let mut before_baseline: Option<f64> = None;
        for (cell, &width) in widths.iter().enumerate() {
            let alignment = ctx
                .child_parent_data_as::<TableCellParentData>(cell)
                .and_then(|pd| pd.vertical_alignment)
                .unwrap_or(self.default_vertical_alignment);
            // A `match`, not `alignment == Baseline`: an equality test lets
            // the next variant added to this enum through in silence, and
            // this one happened to want the same answer only by luck.
            match alignment {
                TableCellVerticalAlignment::Baseline => {
                    let cell_constraints = BoxConstraints::tight_for(Some(width), None);
                    let reported = ctx.child_dry_baseline(cell, cell_constraints, text_baseline)?;
                    let size = ctx.child_dry_layout(cell, cell_constraints)?;
                    let distance = baseline_of_cell(reported, size);
                    before_baseline = Some(before_baseline.map_or(distance, |b| b.max(distance)));
                }
                TableCellVerticalAlignment::Top
                | TableCellVerticalAlignment::Middle
                | TableCellVerticalAlignment::Bottom
                | TableCellVerticalAlignment::Fill
                | TableCellVerticalAlignment::IntrinsicHeight => {}
            }
        }
        Ok(before_baseline)
    }

    fn paint(&self, ctx: &mut flui_rendering::context::PaintContext<'_, Variable>) {
        let row_count = self.row_tops.len().saturating_sub(1);

        // 1. Row decorations.
        for y in 0..row_count {
            if let Some(Some(decoration)) = self.row_decorations.get(y) {
                let rect = Rect::from_ltrb(
                    0.0,
                    self.row_tops[y],
                    self.table_width,
                    self.row_tops[y + 1],
                );
                paint_decoration(
                    ctx,
                    decoration,
                    None,
                    rect,
                    DecorationPaintOptions::default(),
                );
            }
        }

        // 2. Children, row-major order == paint order. Bounded by the grid
        // the last layout actually positioned: a trailing partial row was
        // never given an offset, and painting it would put it at whatever
        // stale or default offset it happened to carry. `hit_test` bounds
        // itself the same way, so what is drawn and what is touchable agree.
        for index in 0..row_count * self.column_count {
            ctx.paint_child(index);
        }

        // 3. Table border, on top of everything.
        if let Some(border) = &self.border {
            let table_height = self.row_tops.last().copied().unwrap_or(0.0);
            let rect = Rect::from_ltrb(0.0, 0.0, self.table_width, table_height);
            let first = usize::from(!self.line_above);
            let end = self
                .row_tops
                .len()
                .saturating_sub(usize::from(!self.line_below));
            let interior_rows = self.row_tops.get(first..end).unwrap_or_default();
            // Precomputed at layout time: which entry is the table's own edge
            // depends on the reading direction, so slicing here would be wrong
            // under `Rtl` (see `interior_column_lefts`).
            let interior_columns: &[f64] = &self.interior_column_lefts;
            let ratio = ctx.device_pixel_ratio();
            border.paint(ctx.canvas(), rect, interior_rows, interior_columns, ratio);
        }
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, TableCellParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        let row_count = self.row_tops.len().saturating_sub(1);
        let child_count = row_count * self.column_count;
        if child_count == 0 {
            return false;
        }
        if let Some(hit) = self.hit_test_rows_in_sequence(ctx, row_count) {
            return hit;
        }
        for i in (0..child_count).rev() {
            if ctx.hit_test_child_at_layout_offset(i) {
                return true;
            }
        }
        false
    }
}

impl RenderTable {
    /// Searches the row tops for the rows that can hold `ctx.position().dy`
    /// and binary-searches each candidate row's cells along the horizontal
    /// axis when the walk lent their laid-out rects (ADR-0440). Returns
    /// `None` when rects are not lent or a cell has no rect, telling
    /// `hit_test` to fall back to the linear scan.
    fn hit_test_rows_in_sequence(
        &self,
        ctx: &mut BoxHitTestContext<'_, Variable, TableCellParentData>,
        row_count: usize,
    ) -> Option<bool> {
        let dy = ctx.position().dy;
        let first_after = self.row_tops[..row_count].partition_point(|&top| top <= dy);
        if first_after == 0 {
            return ctx.try_hit_test_children_in_sequence(
                0..0,
                flui_foundation::geometry::Axis::Horizontal,
            );
        }
        let mut row = first_after;
        let mut non_empty_rows = 0;
        while row > 0 && non_empty_rows < 2 {
            row -= 1;
            let row_start = row * self.column_count;
            let row_end = row_start + self.column_count;
            if self.row_tops[row + 1] > self.row_tops[row] {
                non_empty_rows += 1;
            }
            if ctx.try_hit_test_children_in_sequence(
                row_start..row_end,
                flui_foundation::geometry::Axis::Horizontal,
            )? {
                return Some(true);
            }
        }
        Some(false)
    }
}
