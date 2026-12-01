//! `RenderOverflowBar` — its children in one row when the row fits the width it is given, and
//! otherwise in one column of the same children.
//!
//! # Layout
//!
//! Each child is laid out once, under the bar's constraints loosened, so no child is wider
//! than the bar may be. The row is the children's widths plus `spacing` between each two; it
//! fits when it is no wider than the maximum width, within `PRECISION_ERROR_TOLERANCE` (a sum
//! of fractional widths a rounding error past the maximum is still a row). A row that fits
//! places its children by the main-axis alignment and centres each vertically on the tallest.
//! Otherwise the bar is as wide as the maximum width and stacks its children with
//! `overflow_spacing` between them, in child order from the top (`VerticalDirection::Down`) or
//! from the bottom (`Up`), each placed across the width by `overflow_alignment`. The reading
//! direction mirrors both forms: a row starts at the right in a right-to-left bar, and `Start`
//! and `End` name the reading edges.
//!
//! The bar does not clip: a column taller than a bounded height paints below the bar, and hit
//! testing stops at the bar's own size. Its baseline is the highest of its children's where
//! they are placed, in a layout and in a dry layout alike.

use flui_foundation::geometry::{Offset, PRECISION_ERROR_TOLERANCE, Size};
use flui_foundation::{TextDirection, Variable};
use flui_rendering::{
    RenderResult, RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext, PaintContext,
    },
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};

use super::flex::MainAxisAlignment;
use crate::VerticalDirection;

/// Where a child of an overflow bar's column sits across the bar's width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum OverflowBarAlignment {
    /// At the reading direction's leading edge: the left in a left-to-right bar.
    #[default]
    Start,
    /// At the reading direction's trailing edge: the right in a left-to-right bar.
    End,
    /// Centred across the width.
    Center,
}

/// Lays its children out in a row when the row fits the maximum width, and in a column when it
/// does not (the module documentation gives the rule).
///
/// Children carry [`BoxParentData`], so a child that brings flex parent data (an `Expanded`, a
/// `Flexible` or a `Spacer`) is refused when it is mounted under the bar. Every field but the
/// reported baselines is configuration, which `update_configuration` takes whole.
#[derive(Debug, Clone)]
pub struct RenderOverflowBar {
    /// The gap between two children of the row, in logical pixels.
    spacing: f64,
    /// How the row places its children. `None` sizes the row to its children and places them
    /// as `Start` does; `Some` makes the row as wide as the maximum width, where that is finite.
    alignment: Option<MainAxisAlignment>,
    /// The gap between two children of the column, in logical pixels.
    overflow_spacing: f64,
    /// Where each child of the column sits across the width.
    overflow_alignment: OverflowBarAlignment,
    /// Which end of the column the first child takes.
    overflow_direction: VerticalDirection,
    /// The reading direction, which mirrors the row and names the column's edges.
    text_direction: TextDirection,
    /// The highest alphabetic and ideographic baselines of the children, where the last layout
    /// placed them: `None` before a layout, after one that failed or a changed configuration,
    /// and where no child has one.
    reported_baselines: [Option<f64>; 2],
}

impl Default for RenderOverflowBar {
    fn default() -> Self {
        Self {
            spacing: 0.0,
            alignment: None,
            overflow_spacing: 0.0,
            overflow_alignment: OverflowBarAlignment::Start,
            overflow_direction: VerticalDirection::Down,
            text_direction: TextDirection::Ltr,
            reported_baselines: [None; 2],
        }
    }
}

/// The form a bar's children take at one set of constraints.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    /// One row, as wide as `width` (the children and their spacing), as tall as
    /// `tallest_child`.
    Row { width: f64, tallest_child: f64 },
    /// One column.
    Column,
}

/// What one pass measured: the bar's size, the form its children take, and their sizes in
/// child order.
struct Measured {
    size: Size,
    form: Form,
    child_sizes: Vec<Size>,
}

impl RenderOverflowBar {
    /// A left-to-right bar with no spacing, a row sized to its children and a column that
    /// starts at the top and the leading edge.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder: the gap between two children of the row, in logical pixels. A negative or
    /// non-finite gap is taken as 0, in every build profile.
    #[must_use]
    pub fn with_spacing(mut self, spacing: f64) -> Self {
        self.spacing = gap(spacing);
        self
    }

    /// Builder: how the row places its children. `None` sizes the row to its children; `Some`
    /// makes it as wide as the maximum width, where that is finite.
    #[must_use]
    pub fn with_alignment(mut self, alignment: Option<MainAxisAlignment>) -> Self {
        self.alignment = alignment;
        self
    }

    /// Builder: the gap between two children of the column, in logical pixels. A negative or
    /// non-finite gap is taken as 0, in every build profile.
    #[must_use]
    pub fn with_overflow_spacing(mut self, overflow_spacing: f64) -> Self {
        self.overflow_spacing = gap(overflow_spacing);
        self
    }

    /// Builder: where each child of the column sits across the width.
    #[must_use]
    pub fn with_overflow_alignment(mut self, overflow_alignment: OverflowBarAlignment) -> Self {
        self.overflow_alignment = overflow_alignment;
        self
    }

    /// Builder: which end of the column the first child takes.
    #[must_use]
    pub fn with_overflow_direction(mut self, overflow_direction: VerticalDirection) -> Self {
        self.overflow_direction = overflow_direction;
        self
    }

    /// Builder: the reading direction.
    #[must_use]
    pub fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = text_direction;
        self
    }

    /// Takes the configuration of `configured`, reporting a layout when any of it differs. A
    /// changed configuration drops the recorded baselines, which the layout it reports records
    /// again.
    pub fn update_configuration(&mut self, configured: RenderOverflowBar) -> RenderUpdateImpact {
        if self.same_configuration(&configured) {
            return RenderUpdateImpact::NONE;
        }
        *self = RenderOverflowBar {
            reported_baselines: [None; 2],
            ..configured
        };
        RenderUpdateImpact::LAYOUT
    }

    /// Whether `other` is configured as this bar is. The destructuring names every field, so a
    /// field added to the bar is a compile error here until it is compared or set aside.
    fn same_configuration(&self, other: &RenderOverflowBar) -> bool {
        let RenderOverflowBar {
            spacing,
            alignment,
            overflow_spacing,
            overflow_alignment,
            overflow_direction,
            text_direction,
            reported_baselines: _,
        } = self;
        *spacing == other.spacing
            && *alignment == other.alignment
            && *overflow_spacing == other.overflow_spacing
            && *overflow_alignment == other.overflow_alignment
            && *overflow_direction == other.overflow_direction
            && *text_direction == other.text_direction
    }

    /// The width of a row of children `widths` wide, with `spacing` between each two.
    fn row_width(&self, widths: f64, child_count: usize) -> f64 {
        widths + self.spacing * child_count.saturating_sub(1) as f64
    }

    /// The height of a column of children `heights` tall, with `overflow_spacing` between each
    /// two.
    fn column_height(&self, heights: f64, child_count: usize) -> f64 {
        heights + self.overflow_spacing * child_count.saturating_sub(1) as f64
    }

    /// Whether a row `row_width` wide fits `max_width`. Layout, dry layout and the intrinsic
    /// heights all decide by this; the intrinsic heights measure the row by other widths (see
    /// [`Self::intrinsic_height`]).
    fn fits(row_width: f64, max_width: f64) -> bool {
        row_width - max_width <= PRECISION_ERROR_TOLERANCE
    }

    /// Measures the children with `measure` (a layout or a dry layout) and decides the form
    /// and the bar's size.
    fn measure(
        &self,
        constraints: BoxConstraints,
        child_count: usize,
        mut measure: impl FnMut(usize, BoxConstraints) -> RenderResult<Size>,
    ) -> RenderResult<Measured> {
        if child_count == 0 {
            return Ok(Measured {
                size: constraints.smallest(),
                form: Form::Column,
                child_sizes: Vec::new(),
            });
        }
        let child_constraints = constraints.loosen();
        let mut child_sizes = Vec::with_capacity(child_count);
        let mut widths = 0.0_f64;
        let mut heights = 0.0_f64;
        let mut tallest_child = 0.0_f64;
        for index in 0..child_count {
            let size = measure(index, child_constraints)?;
            widths += size.width;
            heights += size.height;
            tallest_child = tallest_child.max(size.height);
            child_sizes.push(size);
        }
        let row_width = self.row_width(widths, child_count);
        let (size, form) = if Self::fits(row_width, constraints.max_width) {
            // An aligned row takes the whole width, which an unbounded width does not give.
            let width = if self.alignment.is_some() && constraints.max_width.is_finite() {
                constraints.max_width
            } else {
                row_width
            };
            (
                constraints.constrain(Size::new(width, tallest_child)),
                Form::Row {
                    width: row_width,
                    tallest_child,
                },
            )
        } else {
            // A row that does not fit has a finite maximum width to overflow.
            (
                constraints.constrain(Size::new(
                    constraints.max_width,
                    self.column_height(heights, child_count),
                )),
                Form::Column,
            )
        };
        Ok(Measured {
            size,
            form,
            child_sizes,
        })
    }

    /// Visits each child's offset, in child order for the row and from the top for the column.
    fn place(&self, measured: &Measured, mut visit: impl FnMut(usize, Offset)) {
        let child_count = measured.child_sizes.len();
        let bar_width = measured.size.width;
        let right_to_left = matches!(self.text_direction, TextDirection::Rtl);
        match measured.form {
            Form::Row {
                width,
                tallest_child,
            } => {
                let (leading, between) = distribute(
                    self.alignment.unwrap_or(MainAxisAlignment::Start),
                    // A row that fits is at most the tolerance wider than the bar.
                    bar_width - width,
                    self.spacing,
                    child_count,
                );
                let mut cursor = leading;
                for (index, size) in measured.child_sizes.iter().enumerate() {
                    let left_to_right_x = cursor;
                    cursor += size.width + between;
                    // A right-to-left row is the left-to-right one mirrored in the bar's width.
                    let x = if right_to_left {
                        bar_width - left_to_right_x - size.width
                    } else {
                        left_to_right_x
                    };
                    visit(index, Offset::new(x, (tallest_child - size.height) / 2.0));
                }
            }
            Form::Column => {
                let mut y = 0.0_f64;
                let mut place_child = |index: usize| {
                    let size = measured.child_sizes[index];
                    let x = match (self.overflow_alignment, right_to_left) {
                        (OverflowBarAlignment::Start, false)
                        | (OverflowBarAlignment::End, true) => 0.0,
                        (OverflowBarAlignment::Start, true)
                        | (OverflowBarAlignment::End, false) => bar_width - size.width,
                        (OverflowBarAlignment::Center, _) => (bar_width - size.width) / 2.0,
                    };
                    visit(index, Offset::new(x, y));
                    y += size.height + self.overflow_spacing;
                };
                match self.overflow_direction {
                    VerticalDirection::Down => (0..child_count).for_each(&mut place_child),
                    VerticalDirection::Up => (0..child_count).rev().for_each(&mut place_child),
                }
            }
        }
    }

    /// Each child's index with its offset, as [`Self::place`] visits them.
    fn offsets(&self, measured: &Measured) -> Vec<(usize, Offset)> {
        let mut offsets = Vec::with_capacity(measured.child_sizes.len());
        self.place(measured, |index, offset| offsets.push((index, offset)));
        offsets
    }

    /// The bar's height at `width` from each child's height at that width (`child_height`).
    /// The form is decided by a row of each child's maximum intrinsic width bounded by `width`,
    /// as the loosened constraints bound it: an intrinsics query cannot ask a child for its dry
    /// layout. A layout decides by the widths the children take, so the two forms differ when
    /// a child takes another width than that bound, as a line of words that breaks narrower
    /// than its maximum intrinsic width does.
    fn intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
        mut child_height: impl FnMut(&mut BoxIntrinsicsContext<'_>, usize, f64) -> RenderResult<f64>,
    ) -> RenderResult<f64> {
        let child_count = ctx.child_count();
        if child_count == 0 {
            return Ok(0.0);
        }
        let mut widths = 0.0_f64;
        for index in 0..child_count {
            widths += ctx
                .child_max_intrinsic_width(index, f64::INFINITY)?
                .min(width);
        }
        let row = Self::fits(self.row_width(widths, child_count), width);
        let mut tallest = 0.0_f64;
        let mut heights = 0.0_f64;
        for index in 0..child_count {
            let height = child_height(ctx, index, width)?;
            tallest = tallest.max(height);
            heights += height;
        }
        Ok(if row {
            tallest
        } else {
            self.column_height(heights, child_count)
        })
    }
}

/// The baselines a layout records, in the order of [`baseline_slot`].
const BASELINES: [TextBaseline; 2] = [TextBaseline::Alphabetic, TextBaseline::Ideographic];

/// Where `baseline` is kept in the reported baselines.
const fn baseline_slot(baseline: TextBaseline) -> usize {
    match baseline {
        TextBaseline::Alphabetic => 0,
        TextBaseline::Ideographic => 1,
    }
}

/// The higher of `highest` and a child's baseline `child` (from the child's top) placed `dy`
/// down the bar, a non-finite one left out.
fn higher(highest: Option<f64>, child: Option<f64>, dy: f64) -> Option<f64> {
    match child
        .map(|child| child + dy)
        .filter(|placed| placed.is_finite())
    {
        Some(placed) => Some(highest.map_or(placed, |highest| highest.min(placed))),
        None => highest,
    }
}

/// `spacing` as a gap between two children: itself when it is finite and not negative, else 0.
/// A non-finite gap would publish non-finite geometry and a negative one would lay children
/// over each other: with 0 no two children of either form overlap.
fn gap(spacing: f64) -> f64 {
    if spacing.is_finite() && spacing > 0.0 {
        spacing
    } else {
        0.0
    }
}

/// The leading gap and the gap between two of `child_count` children placed by `alignment`
/// in a row with `free` width left over after the children and their `spacing`.
fn distribute(
    alignment: MainAxisAlignment,
    free: f64,
    spacing: f64,
    child_count: usize,
) -> (f64, f64) {
    match alignment {
        MainAxisAlignment::Start => (0.0, spacing),
        MainAxisAlignment::End => (free, spacing),
        MainAxisAlignment::Center => (free / 2.0, spacing),
        MainAxisAlignment::SpaceBetween if child_count < 2 => (0.0, spacing),
        MainAxisAlignment::SpaceBetween => (0.0, spacing + free / (child_count - 1) as f64),
        MainAxisAlignment::SpaceAround => {
            let share = free / child_count as f64;
            (share / 2.0, spacing + share)
        }
        MainAxisAlignment::SpaceEvenly => {
            let share = free / (child_count + 1) as f64;
            (share, spacing + share)
        }
    }
}

impl flui_foundation::inspect::Inspect for RenderOverflowBar {
    fn kind(&self) -> &'static str {
        "RenderOverflowBar"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("spacing", &self.spacing)
            .unit(flui_foundation::inspect::Unit::LogicalPx)
            .default(&0.0_f64);
        out.field("alignment", &self.alignment);
        out.field("overflow_spacing", &self.overflow_spacing)
            .unit(flui_foundation::inspect::Unit::LogicalPx)
            .default(&0.0_f64);
        out.field("overflow_alignment", &self.overflow_alignment)
            .default(&OverflowBarAlignment::Start);
        out.field("overflow_direction", &self.overflow_direction)
            .default(&VerticalDirection::Down);
        out.field("text_direction", &self.text_direction);
    }
}

impl RenderBox for RenderOverflowBar {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        // A layout that fails reports no baseline rather than the last pass's.
        self.reported_baselines = [None; 2];
        let constraints = *ctx.constraints();
        let measured = self.measure(
            constraints,
            ctx.child_count(),
            |index, child_constraints| ctx.layout_child(index, child_constraints),
        )?;
        let mut highest = [None; 2];
        for (index, offset) in self.offsets(&measured) {
            ctx.position_child(index, offset);
            for (slot, baseline) in BASELINES.into_iter().enumerate() {
                let child = ctx.child_distance_to_actual_baseline(index, baseline)?;
                highest[slot] = higher(highest[slot], child, offset.dy);
            }
        }
        self.reported_baselines = highest;
        Ok(measured.size)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        Ok(self.reported_baselines[baseline_slot(baseline)])
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        let measured = self.measure(
            constraints,
            ctx.child_count(),
            |index, child_constraints| ctx.child_dry_layout(index, child_constraints),
        )?;
        let child_constraints = constraints.loosen();
        let mut highest = None;
        for (index, offset) in self.offsets(&measured) {
            let child = ctx.child_dry_baseline(index, child_constraints, baseline)?;
            highest = higher(highest, child, offset.dy);
        }
        Ok(highest)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(self
            .measure(
                constraints,
                ctx.child_count(),
                |index, child_constraints| ctx.child_dry_layout(index, child_constraints),
            )?
            .size)
    }

    /// The widest child's minimum intrinsic width, so the bar leaves each child room for its
    /// own minimum in either form. It decides no form: at this width the bar is a row when the
    /// children fit beside each other and a column otherwise.
    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        (0..ctx.child_count()).try_fold(0.0_f64, |widest, index| {
            Ok(widest.max(ctx.child_min_intrinsic_width(index, f64::INFINITY)?))
        })
    }

    /// The row's: the children's maximum intrinsic widths and the spacing between them. The
    /// bar is a row at this width; it can be a row at a narrower one too, since a child wider
    /// than the bar is laid out as wide as the bar.
    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let child_count = ctx.child_count();
        let mut widths = 0.0_f64;
        for index in 0..child_count {
            widths += ctx.child_max_intrinsic_width(index, f64::INFINITY)?;
        }
        Ok(self.row_width(widths, child_count))
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.intrinsic_height(width, ctx, |ctx, index, width| {
            ctx.child_min_intrinsic_height(index, width)
        })
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.intrinsic_height(width, ctx, |ctx, index, width| {
            ctx.child_max_intrinsic_height(index, width)
        })
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        ctx.paint_children();
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        // The last child paints on top, so it is asked first.
        (0..ctx.child_count())
            .rev()
            .any(|index| ctx.hit_test_child_at_layout_offset(index))
    }
}
