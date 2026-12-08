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
//! - **`TableColumnWidth::Fraction` clamps to `0.0..=1.0`.** This honors
//!   `TableColumnWidth::Fraction`'s own doc contract ("Values are
//!   clamped to the 0.0-1.0 range"); a fraction above one would otherwise
//!   produce a column wider than its container.
//! - **`Max`/`Min` column widths** are supported via
//!   [`TableColumnWidth::Max`]/[`TableColumnWidth::Min`]
//!   (`table_column`): each folds both operands' widths (by
//!   max/min) and flex factors, and nests recursively.
//! - **`Intrinsic`'s optional flex** is supported via
//!   [`TableColumnWidth::Intrinsic`]`{ flex }`: the intrinsic width is the
//!   column's floor and a `Some(flex)` also claims leftover space in the grow
//!   pass.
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

use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::styling::DecorationPaintOptions;
use flui_painting::styling::{BoxDecoration, TableBorder};
use flui_rendering::parent_data::TableCellVerticalAlignment;

use crate::TableColumnWidth;

use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext,
    },
    parent_data::TableCellParentData,
    traits::{RenderBox, TextBaseline},
};

/// Discriminant for [`RenderTable::column_extent`]'s per-cell probe: whether
/// an `Intrinsic` column should measure each cell's minimum or maximum
/// intrinsic width. `Fixed`/`Flex`/`Fraction` columns never touch a cell, so
/// this only matters for the `Intrinsic` variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WidthQuery {
    /// Probe each cell's minimum intrinsic width.
    Min,
    /// Probe each cell's maximum intrinsic width.
    Max,
}

/// Folds two operands' flex factors for a `Max`/`Min` column-width combinator.
///
/// A `None` operand contributes no flex, so the other operand's flex passes
/// through unchanged; when both carry flex, `fold` (`f64::max` for `Max`,
/// `f64::min` for `Min`) picks between them.
fn combine_flex(a: Option<f64>, b: Option<f64>, fold: impl Fn(f64, f64) -> f64) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(fold(a, b)),
        (a, b) => a.or(b),
    }
}

/// Convergence tolerance, in logical pixels, of the two-round shrink in
/// [`RenderTable::compute_column_widths`], as `wrap.rs`'s
/// `PRECISION_TOLERANCE`.
const EPSILON: f64 = 1e-6;

/// Lays out children in a row-major grid: `column_count` cells per row, with
/// per-column width resolved by [`TableColumnWidth`] and each row's height
/// sized to its tallest cell.
///
/// `row_count` is always derived as `child_count / column_count` — there is
/// no `rows` field, mirroring how `RenderStack`/`RenderFlow` never own their
/// own child-adoption bookkeeping (that machinery lives in FLUI's generic
/// `ElementKind::render_variable` multi-child element).
#[derive(Debug, Clone)]
pub struct RenderTable {
    column_count: usize,
    #[expect(
        clippy::disallowed_types,
        reason = "keys are column indices the application authors"
    )]
    column_widths: HashMap<usize, TableColumnWidth>,
    default_column_width: TableColumnWidth,
    default_vertical_alignment: TableCellVerticalAlignment,
    text_baseline: Option<TextBaseline>,
    border: Option<TableBorder>,
    row_decorations: Vec<Option<BoxDecoration>>,

    // Cached geometry, rebuilt on every layout — read by `paint`/`hit_test`.
    /// Row top offsets, length `row_count + 1` (the last entry is the
    /// table's total content height).
    row_tops: Vec<f64>,
    /// Column left offsets, indexed BY COLUMN, length `column_count`.
    ///
    /// Ascending under `Ltr` and descending under `Rtl`, because column 0 is
    /// the rightmost column there. Cell offsets index this directly.
    column_lefts: Vec<f64>,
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
    /// The first row's baseline distance, if any cell in it resolved to
    /// `TableCellVerticalAlignment::Baseline` with a real baseline value.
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
            default_column_width: TableColumnWidth::Flex(1.0),
            default_vertical_alignment: TableCellVerticalAlignment::Top,
            text_baseline: None,
            border: None,
            row_decorations: Vec::new(),
            row_tops: vec![0.0],
            column_lefts: Vec::new(),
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
    pub fn with_column_widths(mut self, column_widths: HashMap<usize, TableColumnWidth>) -> Self {
        self.column_widths = column_widths;
        self
    }

    /// Builder: set the width used by columns with no explicit override.
    // Not `const`: `TableColumnWidth` now owns `Box`ed combinator variants, so
    // reassigning the field runs a destructor a const context cannot evaluate.
    #[must_use]
    pub fn with_default_column_width(mut self, width: TableColumnWidth) -> Self {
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
        column_widths: HashMap<usize, TableColumnWidth>,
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
        width: TableColumnWidth,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.default_column_width == width {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.default_column_width = width;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the default vertical alignment; returns `true` if changed.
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

    /// Updates the table border and reports layout when changed.
    pub fn set_border(
        &mut self,
        border: Option<TableBorder>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.border == border {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.border = border;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the per-row background decorations; returns `true` if changed.
    pub fn set_row_decorations(
        &mut self,
        row_decorations: Vec<Option<BoxDecoration>>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.row_decorations == row_decorations {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.row_decorations = row_decorations;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// The `TableColumnWidth` in effect for column `x` (an explicit override,
    /// or [`Self::default_column_width`]).
    fn column_width_for(&self, x: usize) -> TableColumnWidth {
        self.column_widths
            .get(&x)
            .cloned()
            .unwrap_or_else(|| self.default_column_width.clone())
    }

    /// Resolves ONE column's ideal-or-min width (per `query_kind`) and — only
    /// meaningful when it came from the ideal/max query — its flex factor.
    ///
    /// `Fixed`/`Flex`/`Fraction` never touch a cell (their formula is a pure
    /// function of `container_width`); only `Intrinsic` probes cells, via
    /// `query(index, extent, query_kind)`, taking the max across the column.
    fn column_extent(
        &self,
        x: usize,
        row_count: usize,
        container_width: f64,
        query_kind: WidthQuery,
        query: &mut impl FnMut(usize, f64, WidthQuery) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<(f64, Option<f64>)> {
        let spec = self.column_width_for(x);
        self.extent_for_spec(&spec, x, row_count, container_width, query_kind, query)
    }

    /// Resolves one column-width `spec` (which may be a nested
    /// [`Max`](TableColumnWidth::Max)/[`Min`](TableColumnWidth::Min)
    /// combinator) to a width for `query_kind` and its flex factor.
    ///
    /// The combinators evaluate BOTH operands against the same cells and
    /// `container_width` and fold the results — width by `max`/`min`, flex by
    /// [`combine_flex`]. Recursion depth equals the
    /// nesting depth of the spec (typically 1); each leaf is O(rows) only for
    /// `Intrinsic`, O(1) otherwise.
    fn extent_for_spec(
        &self,
        spec: &TableColumnWidth,
        x: usize,
        row_count: usize,
        container_width: f64,
        query_kind: WidthQuery,
        query: &mut impl FnMut(usize, f64, WidthQuery) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<(f64, Option<f64>)> {
        Ok(match spec {
            TableColumnWidth::Fixed(value) => ((*value), None),
            TableColumnWidth::Flex(flex) => (0.0, Some(*flex)),
            TableColumnWidth::Fraction(fraction) => {
                // See the module doc's "Fraction clamps" note.
                let fraction = fraction.clamp(0.0, 1.0);
                let width = if container_width.is_finite() {
                    fraction * container_width
                } else {
                    0.0
                };
                (width, None)
            }
            TableColumnWidth::Intrinsic { flex } => {
                let mut extent = 0.0_f64;
                for y in 0..row_count {
                    let idx = x + y * self.column_count;
                    extent = extent.max(query(idx, f64::INFINITY, query_kind)?);
                }
                // The intrinsic width is the column's floor; `flex` (if any)
                // lets it also claim leftover space in the grow pass.
                (extent, *flex)
            }
            TableColumnWidth::Max(a, b) => {
                let (wa, fa) =
                    self.extent_for_spec(a, x, row_count, container_width, query_kind, query)?;
                let (wb, fb) =
                    self.extent_for_spec(b, x, row_count, container_width, query_kind, query)?;
                (wa.max(wb), combine_flex(fa, fb, f64::max))
            }
            TableColumnWidth::Min(a, b) => {
                let (wa, fa) =
                    self.extent_for_spec(a, x, row_count, container_width, query_kind, query)?;
                let (wb, fb) =
                    self.extent_for_spec(b, x, row_count, container_width, query_kind, query)?;
                (wa.min(wb), combine_flex(fa, fb, f64::min))
            }
        })
    }

    /// The 4-pass column-width algorithm, generic
    /// over a single intrinsic-width-query closure so `perform_layout`,
    /// `compute_dry_layout`, and the nested call inside
    /// `compute_min_intrinsic_height` all share ONE implementation (mirrors
    /// `RenderStack::compute_size`'s `measure`-closure pattern, `stack.rs`).
    ///
    /// A single combined closure (rather than two separate
    /// `FnMut`-per-query-kind closures) is deliberate: two closures that each
    /// independently capture the same `&mut ctx` cannot both be alive as
    /// function arguments at once (a real borrow-checker constraint, not a
    /// style choice) — one closure discriminated by [`WidthQuery`] sidesteps
    /// it entirely.
    ///
    /// Pass 1: ideal widths + min widths + flex.
    /// Pass 2: grow flexed columns toward the target width, or
    /// grow all columns equally toward `min_width_constraint` if none are
    /// flexed (mutually exclusive branches).
    /// Pass 3: two-round shrink when the table exceeds
    /// `max_width_constraint` — proportional shrink of flexed columns toward
    /// their floors (re-accumulating `total_flex` as columns hit floor), then
    /// equal-delta shrink of the remaining non-floored columns.
    fn compute_column_widths(
        &self,
        row_count: usize,
        min_width_constraint: f64,
        max_width_constraint: f64,
        mut query: impl FnMut(usize, f64, WidthQuery) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<Vec<f64>> {
        let column_count = self.column_count;
        if column_count == 0 {
            return Ok(Vec::new());
        }

        // ---- Pass 1: ideal widths, min widths, flex ---------
        let mut widths = vec![0.0_f64; column_count];
        let mut min_widths = vec![0.0_f64; column_count];
        let mut flexes: Vec<Option<f64>> = vec![None; column_count];

        for x in 0..column_count {
            let (ideal, flex) = self.column_extent(
                x,
                row_count,
                max_width_constraint,
                WidthQuery::Max,
                &mut query,
            )?;
            let (min_w, _) = self.column_extent(
                x,
                row_count,
                max_width_constraint,
                WidthQuery::Min,
                &mut query,
            )?;
            widths[x] = ideal;
            min_widths[x] = min_w;
            flexes[x] = flex;
        }

        Self::grow_and_shrink_column_widths(
            &mut widths,
            &min_widths,
            &mut flexes,
            min_width_constraint,
            max_width_constraint,
        );

        Ok(widths.into_iter().collect())
    }

    /// Passes 2 and 3 of the column-width algorithm,
    /// factored out of [`Self::compute_column_widths`]'s cell-touching Pass 1
    /// so the grow/shrink arithmetic can be exercised directly against
    /// hand-picked `widths`/`min_widths`/`flexes` — including an
    /// adversarial scenario: a
    /// low-ideal/high-flex column paired with a high-ideal/low-flex column
    /// under a tiny `max_width_constraint` must shrink toward each column's
    /// floor without ever going negative.
    ///
    /// Pass 2: grows flexed columns toward the target width (`max_width_constraint`
    /// if finite, else `min_width_constraint`), or — absent any flex — grows
    /// all columns equally toward `min_width_constraint` (mutually exclusive
    /// branches).
    /// Pass 3: if the table exceeds `max_width_constraint`, shrinks in two
    /// rounds — proportional shrink of flexed columns toward their floors
    /// (re-accumulating `total_flex` as columns hit floor), then equal-delta
    /// shrink of the remaining non-floored columns.
    fn grow_and_shrink_column_widths(
        widths: &mut [f64],
        min_widths: &[f64],
        flexes: &mut [Option<f64>],
        min_width_constraint: f64,
        max_width_constraint: f64,
    ) {
        let column_count = widths.len();
        debug_assert_eq!(min_widths.len(), column_count);
        debug_assert_eq!(flexes.len(), column_count);
        if column_count == 0 {
            return;
        }

        let mut table_width: f64 = widths.iter().sum();
        let unflexed_table_width: f64 = widths
            .iter()
            .zip(flexes.iter())
            .filter_map(|(w, f)| f.is_none().then_some(*w))
            .sum();
        let mut total_flex: f64 = flexes.iter().flatten().sum();

        // ---- Pass 2: grow toward the target width ---------------------------
        if total_flex > 0.0 {
            // This can only grow the table, but it WILL grow the table at
            // least as big as the target width.
            let target_width = if max_width_constraint.is_finite() {
                max_width_constraint
            } else {
                min_width_constraint
            };
            if table_width < target_width {
                let remaining_width = target_width - unflexed_table_width;
                for x in 0..column_count {
                    if let Some(flex) = flexes[x] {
                        let flexed_width = remaining_width * flex / total_flex;
                        if widths[x] < flexed_width {
                            table_width += flexed_width - widths[x];
                            widths[x] = flexed_width;
                        }
                    }
                }
            }
        } else if table_width < min_width_constraint {
            // Steps 2 and 3 are mutually exclusive.
            let delta = (min_width_constraint - table_width) / column_count as f64;
            for w in widths.iter_mut() {
                *w += delta;
            }
            table_width = min_width_constraint;
        }

        // ---- Pass 3: shrink to fit the max width constraint ------------------
        if table_width > max_width_constraint {
            let mut deficit = table_width - max_width_constraint;
            let mut available_columns = column_count;

            // Round 1: proportionally shrink flexed columns toward their
            // floors, re-accumulating `total_flex` as columns hit floor.
            while deficit > EPSILON && total_flex > EPSILON {
                let mut new_total_flex = 0.0_f64;
                for x in 0..column_count {
                    if let Some(flex) = flexes[x] {
                        let new_width = widths[x] - deficit * flex / total_flex;
                        if new_width <= min_widths[x] {
                            deficit -= widths[x] - min_widths[x];
                            widths[x] = min_widths[x];
                            flexes[x] = None;
                            available_columns -= 1;
                        } else {
                            deficit -= widths[x] - new_width;
                            widths[x] = new_width;
                            new_total_flex += flex;
                        }
                        debug_assert!(widths[x] >= 0.0, "column {x} width went negative");
                    }
                }
                total_flex = new_total_flex;
            }

            // Round 2: equal-delta shrink of whatever isn't at its floor yet.
            while deficit > EPSILON && available_columns > 0 {
                let delta = deficit / available_columns as f64;
                let mut new_available_columns = 0;
                for x in 0..column_count {
                    let available_delta = widths[x] - min_widths[x];
                    if available_delta > 0.0 {
                        if available_delta <= delta {
                            deficit -= widths[x] - min_widths[x];
                            widths[x] = min_widths[x];
                        } else {
                            deficit -= delta;
                            widths[x] -= delta;
                            new_available_columns += 1;
                        }
                    }
                }
                available_columns = new_available_columns;
            }
        }
    }
}

impl flui_foundation::inspect::Inspect for RenderTable {
    fn kind(&self) -> &'static str {
        "RenderTable"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        // `TableColumnWidth` is a recursive enum (`Max`/`Min` box two more), so no single
        // typed value describes it; it stays a counted `Debug` field.
        out.field("column_count", &self.column_count);
        out.field(
            "default_vertical_alignment",
            &self.default_vertical_alignment,
        );
        #[expect(
            deprecated,
            reason = "TableColumnWidth carries fractions and nested widths, with no single typed value"
        )]
        out.value(
            "default_column_width",
            flui_foundation::inspect::Value::Debug(flui_foundation::inspect::Untyped::new(
                &self.default_column_width,
            )),
        );
        out.field("has_border", &self.border.is_some());
    }
}

impl RenderBox for RenderTable {
    type Arity = Variable;
    type ParentData = TableCellParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, TableCellParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        let child_count = ctx.child_count();
        let column_count = self.column_count;

        if column_count == 0 || child_count == 0 {
            self.row_tops = vec![0.0];
            self.column_lefts = Vec::new();
            self.interior_column_lefts = Vec::new();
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

        let widths = self.compute_column_widths(
            row_count,
            constraints.min_width,
            constraints.max_width,
            |i, h, kind| match kind {
                WidthQuery::Min => ctx.child_min_intrinsic_width(i, h),
                WidthQuery::Max => ctx.child_max_intrinsic_width(i, h),
            },
        )?;

        // Column positions, indexed BY COLUMN. Two
        // branches: `Ltr` fills forward from the left edge, `Rtl` fills
        // BACKWARD from the right, so column 0 ends up rightmost.
        let mut column_lefts = vec![0.0; column_count];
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
        let interior_column_lefts: Vec<f64> = match self.text_direction {
            TextDirection::Ltr => column_lefts[1..].to_vec(),
            TextDirection::Rtl => column_lefts[..column_count - 1].to_vec(),
        };

        let mut row_tops = Vec::with_capacity(row_count + 1);
        self.baseline_distance = None;
        let mut row_top = 0.0_f64;

        for y in 0..row_count {
            row_tops.push(row_top);

            // Resolve each cell's effective alignment once, and stamp `x`/`y`
            // onto its parent data for API/diagnostics —
            // RenderTable's own layout logic never reads them back.
            let mut alignments = Vec::with_capacity(column_count);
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
            let mut row_height = 0.0_f64;
            let mut have_baseline = false;
            let mut before_baseline = 0.0_f64;
            let mut after_baseline = 0.0_f64;
            let mut baselines = vec![0.0; column_count];
            let mut cell_sizes = vec![Size::ZERO; column_count];

            for x in 0..column_count {
                let idx = x + y * column_count;
                match alignments[x] {
                    TableCellVerticalAlignment::Baseline => {
                        let cc = BoxConstraints::tight_for(Some(widths[x]), None);
                        let size = ctx.layout_child(idx, cc)?;
                        cell_sizes[x] = size;
                        // A cell missing an actual baseline (or the table
                        // missing an explicit `text_baseline`) degrades to a
                        // top-anchored contribution — this also covers an
                        // unset `text_baseline` instead of asserting
                        // (library code must not panic on a config gap).
                        let baseline = self
                            .text_baseline
                            .map(|kind| ctx.child_distance_to_actual_baseline(idx, kind))
                            .transpose()?
                            .flatten();
                        match baseline {
                            Some(distance) => {
                                before_baseline = before_baseline.max(distance);
                                after_baseline = after_baseline.max(size.height - distance);
                                baselines[x] = distance;
                                have_baseline = true;
                            }
                            None => {
                                row_height = row_height.max(size.height);
                            }
                        }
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
                        row_height = row_height.max(size.height);
                    }
                    TableCellVerticalAlignment::Fill => {
                        // Not measured here — laid out in the position pass
                        // once `row_height` is final.
                    }
                }
            }

            if have_baseline {
                if y == 0 {
                    self.baseline_distance = Some(before_baseline);
                }
                row_height = row_height.max(before_baseline + after_baseline);
            }

            // ---- Position pass ----------------------------------------------
            for x in 0..column_count {
                let idx = x + y * column_count;
                let offset = match alignments[x] {
                    TableCellVerticalAlignment::Baseline => {
                        Offset::new(column_lefts[x], row_top + before_baseline - baselines[x])
                    }
                    TableCellVerticalAlignment::Top => Offset::new(column_lefts[x], row_top),
                    TableCellVerticalAlignment::Middle => Offset::new(
                        column_lefts[x],
                        row_top + (row_height - cell_sizes[x].height) / 2.0,
                    ),
                    TableCellVerticalAlignment::Bottom => {
                        Offset::new(column_lefts[x], row_top + row_height - cell_sizes[x].height)
                    }
                    // Both are re-laid-out tight to the settled row height;
                    // they differ only in whether the measure pass above saw
                    // them.
                    TableCellVerticalAlignment::Fill
                    | TableCellVerticalAlignment::IntrinsicHeight => {
                        let cc = BoxConstraints::tight_for(Some(widths[x]), Some(row_height));
                        ctx.layout_child(idx, cc)?;
                        Offset::new(column_lefts[x], row_top)
                    }
                };
                ctx.position_child(idx, offset);
            }

            row_top += row_height;
        }
        row_tops.push(row_top);

        self.row_tops = row_tops;
        self.column_lefts = column_lefts;
        self.interior_column_lefts = interior_column_lefts;
        self.table_width = table_width;

        Ok(constraints.constrain(Size::new(table_width, row_top)))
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
            |i, h, kind| match kind {
                WidthQuery::Min => ctx.child_min_intrinsic_width(i, h),
                WidthQuery::Max => ctx.child_max_intrinsic_width(i, h),
            },
        )?;
        let table_width = widths.iter().copied().fold(0.0, |a, b| a + b);

        let mut row_top = 0.0_f64;
        for y in 0..row_count {
            let mut row_height = 0.0_f64;
            for (x, &width) in widths.iter().enumerate() {
                let idx = x + y * column_count;
                let alignment = ctx
                    .child_parent_data_as::<TableCellParentData>(idx)
                    .and_then(|pd| pd.vertical_alignment)
                    .unwrap_or(self.default_vertical_alignment);
                match alignment {
                    TableCellVerticalAlignment::Baseline => {
                        // Baseline metrics require a real layout pass, so
                        // this combination is unsupported for dry layout.
                        return Ok(Size::ZERO);
                    }
                    TableCellVerticalAlignment::Top
                    | TableCellVerticalAlignment::Middle
                    | TableCellVerticalAlignment::Bottom
                    | TableCellVerticalAlignment::IntrinsicHeight => {
                        let cc = BoxConstraints::tight_for(Some(width), None);
                        let size = ctx.child_dry_layout(idx, cc)?;
                        row_height = row_height.max(size.height);
                    }
                    TableCellVerticalAlignment::Fill => {}
                }
            }
            row_top += row_height;
        }

        Ok(constraints.constrain(Size::new(table_width, row_top)))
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
        let mut query = |i: usize, h: f64, kind: WidthQuery| match kind {
            WidthQuery::Min => ctx.child_min_intrinsic_width(i, h),
            WidthQuery::Max => ctx.child_max_intrinsic_width(i, h),
        };
        let mut total = 0.0_f64;
        for x in 0..column_count {
            let (min_w, _) =
                self.column_extent(x, row_count, f64::INFINITY, WidthQuery::Min, &mut query)?;
            total += min_w;
        }
        Ok(total)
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
        let mut query = |i: usize, h: f64, kind: WidthQuery| match kind {
            WidthQuery::Min => ctx.child_min_intrinsic_width(i, h),
            WidthQuery::Max => ctx.child_max_intrinsic_width(i, h),
        };
        let mut total = 0.0_f64;
        for x in 0..column_count {
            let (max_w, _) =
                self.column_extent(x, row_count, f64::INFINITY, WidthQuery::Max, &mut query)?;
            total += max_w;
        }
        Ok(total)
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
            self.compute_column_widths(row_count, min_width, max_width, |i, h, kind| match kind {
                WidthQuery::Min => ctx.child_min_intrinsic_width(i, h),
                WidthQuery::Max => ctx.child_max_intrinsic_width(i, h),
            })?;

        // The most expensive intrinsic dimension function — note MAX even
        // inside the MIN function, kept deliberately.
        let mut total = 0.0_f64;
        for y in 0..row_count {
            let mut row_height = 0.0_f64;
            for (x, &width) in widths.iter().enumerate() {
                let idx = x + y * column_count;
                row_height = row_height.max(ctx.child_max_intrinsic_height(idx, width)?);
            }
            total += row_height;
        }
        Ok(total)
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
            |i, h, kind| match kind {
                WidthQuery::Min => ctx.child_min_intrinsic_width(i, h),
                WidthQuery::Max => ctx.child_max_intrinsic_width(i, h),
            },
        )?;

        // First row (indices `0..column_count`): the table baseline is the max
        // dry-baseline over its `Baseline`-aligned cells (the live path's
        // `before_baseline`), or `None` if none report a baseline.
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
                    if let Some(distance) =
                        ctx.child_dry_baseline(cell, cell_constraints, text_baseline)?
                    {
                        before_baseline =
                            Some(before_baseline.map_or(distance, |b| b.max(distance)));
                    }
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
                decoration.paint(ctx.canvas(), rect, DecorationPaintOptions::default());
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
            let interior_rows: &[f64] = if self.row_tops.len() > 2 {
                &self.row_tops[1..self.row_tops.len() - 1]
            } else {
                &[]
            };
            // Precomputed at layout time: which entry is the table's own edge
            // depends on the reading direction, so slicing here would be wrong
            // under `Rtl` (see `interior_column_lefts`).
            let interior_columns: &[f64] = &self.interior_column_lefts;
            border.paint(ctx.canvas(), rect, interior_rows, interior_columns);
        }
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, TableCellParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        let row_count = self.row_tops.len().saturating_sub(1);
        let child_count = row_count * self.column_count;
        for i in (0..child_count).rev() {
            if ctx.hit_test_child_at_layout_offset(i) {
                return true;
            }
        }
        false
    }
}

// =============================================================================
// Tests — compute_column_widths, pass by pass
// =============================================================================

#[cfg(test)]
mod tests {

    use super::*;

    /// A table whose `column_widths` map assigns one `TableColumnWidth` per
    /// column index `0..widths.len()`.
    #[expect(
        clippy::disallowed_types,
        reason = "the map is the application-authored argument of `with_column_widths`"
    )]
    fn table_with(widths: &[TableColumnWidth]) -> RenderTable {
        let column_widths = widths
            .iter()
            .enumerate()
            .map(|(x, w)| (x, w.clone()))
            .collect::<HashMap<_, _>>();
        RenderTable::new(widths.len()).with_column_widths(column_widths)
    }

    /// A query closure that panics if called — proves `Fixed`/`Flex`/
    /// `Fraction` columns never touch a cell (only `Intrinsic` may).
    fn deny_query() -> impl FnMut(usize, f64, WidthQuery) -> flui_rendering::RenderResult<f64> {
        |index, extent, kind| {
            panic!(
                "non-Intrinsic column queried child {index} ({kind:?} @ {extent}) — \
                 Fixed/Flex/Fraction must never touch a cell"
            )
        }
    }

    #[test]
    fn fraction_value_above_one_is_clamped() {
        // `TableColumnWidth::Fraction`'s doc contract promises a 0.0..=1.0
        // clamp (see the module doc's "Fraction clamps" note), so 1.5 must behave as 1.0,
        // not produce a 150px column from a 100px container.
        let table = table_with(&[TableColumnWidth::Fraction(1.5)]);
        let widths = table
            .compute_column_widths(1, 0.0, 100.0, deny_query())
            .expect("fraction columns require no child measurement");
        assert_eq!(widths, vec![100.0]);
    }
}
