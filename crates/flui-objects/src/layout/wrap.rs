//! `RenderWrap` — lays children out in runs along the main axis,
//! wrapping to a new run when the next child would overflow.
//!
//! # Layout
//!
//! The layout algorithm — run-building loop, run metrics, main/cross-axis
//! sizing, and the two-pass positioning (`run_alignment` distributes free space
//! between runs; `alignment` distributes free space within a run;
//! `cross_axis_alignment` places each child within its run's cross extent).
//!
//! # Axis flipping
//!
//! `text_direction` flips the HORIZONTAL axis and `vertical_direction` the
//! VERTICAL one; which of those is the main axis depends on `direction`.
//! So a horizontal wrap under
//! `Rtl` fills each run from the right, while a VERTICAL wrap under `Rtl`
//! keeps its top-to-bottom main axis and instead lays its runs out
//! right-to-left. Both default to unflipped (`Ltr`, `Down`), which is the
//! behaviour every caller predating this had.

use crate::VerticalDirection;
use crate::shown::OverflowClip;
use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::Axis;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::paint::Clip;

use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext, PaintContext,
    },
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};

// Re-export the alignment types so `layout::*` / `crate::*` exposes them.
// This `pub use` also serves as the module-level import for the code below.
pub use super::wrap_alignment::{WrapAlignment, WrapCrossAlignment};

/// Precision tolerance for run-overflow detection, at the `f64` scale
/// (ADR-0098).
const PRECISION_TOLERANCE: f64 = flui_foundation::geometry::PRECISION_ERROR_TOLERANCE;

// ── Layout helpers ────────────────────────────────────────────────────────────

/// Compute `(leading, between)` pixel spacings for `alignment`.
///
/// * `free_space` — unused extent (already `max(0, …)`-clamped by the caller),
/// * `item_spacing` — mandatory gap between adjacent items,
/// * `item_count` — number of items (children in the run, or runs).
///
/// * `flipped` — whether this axis runs in the reverse direction.
///
/// Only `Start` and `End`
/// are flip-sensitive: reversing the visitation order alone does NOT move
/// `Start` to the opposite physical edge when there is free space, because the
/// leading space is still measured from the unflipped edge. `Center`,
/// `SpaceAround` and `SpaceEvenly` are symmetric, so the flag cannot change
/// them; `SpaceBetween` is symmetric too except in the one-item case, where it
/// delegates to `Start` and therefore inherits the flip.
fn distribute_space(
    alignment: WrapAlignment,
    free_space: f64,
    item_spacing: f64,
    item_count: usize,
    flipped: bool,
) -> (f64, f64) {
    match alignment {
        WrapAlignment::Start => (if flipped { free_space } else { 0.0 }, item_spacing),
        // `End` is `Start` with the flip inverted, kept as a delegation so
        // the two cannot drift apart.
        WrapAlignment::End => distribute_space(
            WrapAlignment::Start,
            free_space,
            item_spacing,
            item_count,
            !flipped,
        ),
        WrapAlignment::Center => (free_space / 2.0, item_spacing),
        WrapAlignment::SpaceBetween => {
            if item_count < 2 {
                distribute_space(
                    WrapAlignment::Start,
                    free_space,
                    item_spacing,
                    item_count,
                    flipped,
                )
            } else {
                let between = free_space / (item_count - 1) as f64 + item_spacing;
                (0.0, between)
            }
        }
        WrapAlignment::SpaceAround => {
            let per_item = free_space / item_count as f64;
            (per_item / 2.0, per_item + item_spacing)
        }
        WrapAlignment::SpaceEvenly => {
            let per_gap = free_space / (item_count + 1) as f64;
            (per_gap, per_gap + item_spacing)
        }
    }
}

/// Cross-axis pixel offset for a child of `child_cross` pixels in a run whose
/// cross extent is `run_cross` pixels.
fn cross_axis_child_offset(alignment: WrapCrossAlignment, run_cross: f64, child_cross: f64) -> f64 {
    match alignment {
        WrapCrossAlignment::Start => 0.0,
        WrapCrossAlignment::End => run_cross - child_cross,
        WrapCrossAlignment::Center => (run_cross - child_cross) / 2.0,
    }
}

// ── Run descriptor ────────────────────────────────────────────────────────────

/// Metrics accumulated for one complete run during `perform_layout`.
struct RunMetrics {
    /// Index of the first child in this run.
    first_child_index: usize,
    /// Number of children in this run.
    child_count: usize,
    /// Total main-axis extent of this run: sum of child main extents plus the
    /// spacing gaps between them.
    main_axis_extent: f64,
    /// Maximum cross-axis extent among all children in this run.
    cross_axis_extent: f64,
}

/// Intermediate result of the wrap sizing pass (Phases 1-2), shared between
/// `perform_layout` (which continues to Phase 3 positioning) and
/// `compute_dry_layout` (which only needs the container size).
struct WrapSizes {
    /// Constrained container size.
    container: Size,
    /// Run descriptors built in Phase 1; used by Phase 3 for positioning.
    runs: Vec<RunMetrics>,
    /// Per-child sizes in child order, parallel to the child index; used by
    /// Phase 3 to compute each child's main/cross extent and offset.
    child_sizes: Vec<Size>,
}

// ── RenderWrap ────────────────────────────────────────────────────────────────

/// Lays children out sequentially along `direction`,
/// starting a new run in the cross axis when the next child would overflow the
/// available main-axis extent.
///
/// Child paint offsets are stored in
/// [`BoxParentData::offset`](flui_rendering::parent_data::BoxParentData).
///
/// # Alignment
///
/// [`WrapAlignment::Start`] / [`WrapAlignment::End`] and
/// [`WrapCrossAlignment::Start`] / [`WrapCrossAlignment::End`] follow
/// the configured text and vertical directions.
#[derive(Debug, Clone)]
pub struct RenderWrap {
    /// The axis along which children are arranged before wrapping.
    direction: Axis,
    /// Alignment of children within each run on the main axis.
    alignment: WrapAlignment,
    /// Minimum gap between adjacent children within a run.
    spacing: f64,
    /// Alignment of runs along the cross axis.
    run_alignment: WrapAlignment,
    /// Minimum gap between adjacent runs.
    run_spacing: f64,
    /// Alignment of each child within its run on the cross axis.
    cross_axis_alignment: WrapCrossAlignment,
    /// Reading direction, which decides whether the HORIZONTAL axis is
    /// flipped. `None` means "not provided" and is treated as `Ltr` rather
    /// than panicking.
    text_direction: Option<TextDirection>,
    /// Whether the VERTICAL axis is flipped. `Down` is the default.
    vertical_direction: VerticalDirection,
    /// Cached child count from the most recent `perform_layout` call; used by
    /// `hit_test` which executes after layout.
    child_count: usize,
    /// How content that overflows this wrap is clipped: paint, semantics and
    /// the input regions are cut alike.
    ///
    /// `Clip::None` by default — a `Wrap` is a layout, not a viewport, and
    /// most of them never overflow, so they do not pay
    /// for a clip layer they do not need.
    clip_behavior: Clip,
    /// Whether the wrap must clip: its content was larger than the box at the
    /// last layout whose answer was committed, or no layout has committed one
    /// (`crate::shown`).
    overflow: OverflowClip,
    reported_baselines: [Option<f64>; 2],
}

impl Default for RenderWrap {
    fn default() -> Self {
        Self {
            direction: Axis::Horizontal,
            alignment: WrapAlignment::Start,
            spacing: 0.0,
            run_alignment: WrapAlignment::Start,
            run_spacing: 0.0,
            cross_axis_alignment: WrapCrossAlignment::Start,
            child_count: 0,
            clip_behavior: Clip::None,
            overflow: OverflowClip::new(),
            reported_baselines: [None; 2],
            // Unflipped by default, which is what every caller predating the
            // axis-flip port observed.
            text_direction: None,
            vertical_direction: VerticalDirection::Down,
        }
    }
}

impl RenderWrap {
    /// Creates a `RenderWrap` with horizontal direction,
    /// all alignments [`Start`](WrapAlignment::Start), zero spacing.
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates widget-owned layout configuration while preserving the child
    /// count committed by layout.
    pub fn update_configuration(
        &mut self,
        direction: Axis,
        alignment: WrapAlignment,
        spacing: f64,
        run_alignment: WrapAlignment,
        run_spacing: f64,
        cross_axis_alignment: WrapCrossAlignment,
    ) -> flui_rendering::RenderUpdateImpact {
        let changed = self.direction != direction
            || self.alignment != alignment
            || self.spacing != spacing
            || self.run_alignment != run_alignment
            || self.run_spacing != run_spacing
            || self.cross_axis_alignment != cross_axis_alignment;
        self.direction = direction;
        self.alignment = alignment;
        self.spacing = spacing;
        self.run_alignment = run_alignment;
        self.run_spacing = run_spacing;
        self.cross_axis_alignment = cross_axis_alignment;
        if changed {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// Builder: sets the main-axis direction.
    #[must_use]
    pub fn with_direction(mut self, direction: Axis) -> Self {
        self.direction = direction;
        self
    }

    /// Builder: sets alignment of children within each run on the main axis.
    #[must_use]
    pub fn with_alignment(mut self, alignment: WrapAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// Builder: sets the minimum gap between children within a run.
    #[must_use]
    pub fn with_spacing(mut self, spacing: f64) -> Self {
        self.spacing = spacing;
        self
    }

    /// Builder: sets alignment of runs along the cross axis.
    #[must_use]
    pub fn with_run_alignment(mut self, run_alignment: WrapAlignment) -> Self {
        self.run_alignment = run_alignment;
        self
    }

    /// Builder: sets the minimum gap between adjacent runs.
    #[must_use]
    pub fn with_run_spacing(mut self, run_spacing: f64) -> Self {
        self.run_spacing = run_spacing;
        self
    }

    /// Builder: sets alignment of each child within its run on the cross axis.
    #[must_use]
    pub fn with_cross_axis_alignment(mut self, alignment: WrapCrossAlignment) -> Self {
        self.cross_axis_alignment = alignment;
        self
    }

    /// Builder: sets the reading direction that flips the horizontal axis.
    #[must_use]
    pub fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = Some(text_direction);
        self
    }

    /// Sets the reading direction that flips the horizontal axis; a change
    /// lays the wrap out again.
    pub fn set_text_direction(
        &mut self,
        text_direction: TextDirection,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.text_direction.replace(text_direction) == Some(text_direction) {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            flui_rendering::RenderUpdateImpact::LAYOUT
        }
    }

    /// Builder: sets the vertical direction that flips the vertical axis.
    #[must_use]
    pub fn with_vertical_direction(mut self, vertical_direction: VerticalDirection) -> Self {
        self.vertical_direction = vertical_direction;
        self
    }

    /// Updates the vertical direction and reports layout when changed.
    pub fn set_vertical_direction(
        &mut self,
        vertical_direction: VerticalDirection,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.vertical_direction == vertical_direction {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.vertical_direction = vertical_direction;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// `(flip_main, flip_cross)` for this wrap's own axes.
    ///
    /// The reading
    /// direction decides the HORIZONTAL flip and `vertical_direction` the
    /// VERTICAL one, and which of those lands on the main axis depends on
    /// `direction` — so a vertical wrap's MAIN axis is flipped by
    /// `VerticalDirection::Up` and its CROSS axis by `TextDirection::Rtl`,
    /// the reverse of a horizontal one. Getting that swap wrong is invisible
    /// on a horizontal wrap, which is why the tests cover both directions.
    fn axes_flipped(&self) -> (bool, bool) {
        let flip_horizontal = matches!(self.text_direction.unwrap_or_default(), TextDirection::Rtl);
        let flip_vertical = matches!(self.vertical_direction, VerticalDirection::Up);
        match self.direction {
            Axis::Horizontal => (flip_horizontal, flip_vertical),
            Axis::Vertical => (flip_vertical, flip_horizontal),
        }
    }

    // ── Axis helpers ─────────────────────────────────────────────────────────

    fn main_extent(&self, size: Size) -> f64 {
        match self.direction {
            Axis::Horizontal => size.width,
            Axis::Vertical => size.height,
        }
    }

    fn cross_extent(&self, size: Size) -> f64 {
        match self.direction {
            Axis::Horizontal => size.height,
            Axis::Vertical => size.width,
        }
    }

    fn make_offset(&self, main: f64, cross: f64) -> Offset {
        match self.direction {
            Axis::Horizontal => Offset::new(main, cross),
            Axis::Vertical => Offset::new(cross, main),
        }
    }

    /// How content that overflows this wrap is clipped: paint, semantics and
    /// the input regions are cut alike.
    #[must_use]
    pub const fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// Sets how overflowing content is clipped. `Clip::None` clips nothing.
    /// Reports paint and semantics, since the clip also bounds the children's
    /// accessible geometry.
    pub fn set_clip_behavior(&mut self, clip_behavior: Clip) -> flui_rendering::RenderUpdateImpact {
        if self.clip_behavior == clip_behavior {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.clip_behavior = clip_behavior;
        flui_rendering::RenderUpdateImpact::PAINT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Builder form of [`set_clip_behavior`](Self::set_clip_behavior).
    #[must_use]
    pub const fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Whether the content overflowed the wrap at the last layout. `true`
    /// before the first layout and after a layout that failed, that a
    /// descendant degraded or whose size the walk refused: the wrap then
    /// clips to the size it keeps.
    #[must_use]
    pub const fn has_visual_overflow(&self) -> bool {
        self.overflow.clips()
    }

    /// Maximum main-axis extent allowed by the incoming constraints.
    fn main_limit(&self, constraints: &BoxConstraints) -> f64 {
        match self.direction {
            Axis::Horizontal => constraints.max_width,
            Axis::Vertical => constraints.max_height,
        }
    }

    /// Child constraints: loose on the cross axis, bounded by the incoming
    /// max on the main axis.
    fn child_constraints(&self, parent: &BoxConstraints) -> BoxConstraints {
        match self.direction {
            Axis::Horizontal => BoxConstraints::new(0.0, parent.max_width, 0.0, f64::INFINITY),
            Axis::Vertical => BoxConstraints::new(0.0, f64::INFINITY, 0.0, parent.max_height),
        }
    }

    /// Constrain `(main, cross)` extents against `constraints` and return a
    /// [`Size`] (swapping axes for vertical direction).
    fn constrain_size(&self, constraints: &BoxConstraints, main: f64, cross: f64) -> Size {
        match self.direction {
            Axis::Horizontal => Size::new(
                constraints.constrain_width(main),
                constraints.constrain_height(cross),
            ),
            Axis::Vertical => Size::new(
                constraints.constrain_width(cross),
                constraints.constrain_height(main),
            ),
        }
    }

    // ── Shared sizing core ────────────────────────────────────────────────────

    /// Phases 1-2 of wrap layout, shared between `perform_layout` and
    /// `compute_dry_layout`.
    ///
    /// **Phase 1 — run building**: iterates children, calling `measure` for
    /// each, and accumulates [`RunMetrics`] descriptors. A new run starts
    /// when the current run's main extent plus `spacing` plus the next
    /// child's main extent exceeds the main-axis limit by more than
    /// [`PRECISION_TOLERANCE`].
    ///
    /// **Phase 2 — container sizing**: constrains the union of run extents
    /// against `constraints` to produce the final [`Size`].
    ///
    /// `measure(i, constraints)` is either `ctx.layout_child` (real layout)
    /// or `ctx.child_dry_layout` (dry layout).
    fn compute_runs(
        &self,
        constraints: BoxConstraints,
        child_count: usize,
        mut measure: impl FnMut(usize, BoxConstraints) -> flui_rendering::RenderResult<Size>,
    ) -> flui_rendering::RenderResult<WrapSizes> {
        if child_count == 0 {
            return Ok(WrapSizes {
                container: constraints.smallest(),
                runs: vec![],
                child_sizes: vec![],
            });
        }

        let child_constraints = self.child_constraints(&constraints);
        let main_limit = self.main_limit(&constraints);

        // Phase 1 — lay out children + build run descriptors.
        let mut child_sizes: Vec<Size> = Vec::with_capacity(child_count);
        let mut runs: Vec<RunMetrics> = Vec::new();

        let mut run_first_child = 0_usize;
        let mut run_child_count = 0_usize;
        let mut run_main = 0.0_f64;
        let mut run_cross = 0.0_f64;

        for i in 0..child_count {
            let child_size = measure(i, child_constraints)?;
            child_sizes.push(child_size);

            let child_main = self.main_extent(child_size);
            let child_cross = self.cross_extent(child_size);

            // The shared core applies PRECISION_TOLERANCE in both the real
            // and dry layout paths, so a sub-tolerance overflow cannot make
            // dry and real sizing diverge: dry == real.
            let needs_new_run = run_child_count > 0
                && run_main + child_main + self.spacing - main_limit > PRECISION_TOLERANCE;

            if needs_new_run {
                runs.push(RunMetrics {
                    first_child_index: run_first_child,
                    child_count: run_child_count,
                    main_axis_extent: run_main,
                    cross_axis_extent: run_cross,
                });
                run_first_child = i;
                run_child_count = 1;
                run_main = child_main;
                run_cross = child_cross;
            } else {
                if run_child_count > 0 {
                    run_main += self.spacing;
                }
                run_main += child_main;
                run_cross = run_cross.max(child_cross);
                run_child_count += 1;
            }
        }
        // Flush the last run (always non-empty because child_count > 0).
        runs.push(RunMetrics {
            first_child_index: run_first_child,
            child_count: run_child_count,
            main_axis_extent: run_main,
            cross_axis_extent: run_cross,
        });

        // Phase 2 — compute container size.
        let num_runs = runs.len();
        let total_run_cross_gap = self.run_spacing * num_runs.saturating_sub(1) as f64;
        let total_cross: f64 =
            runs.iter().map(|r| r.cross_axis_extent).sum::<f64>() + total_run_cross_gap;
        let max_run_main: f64 = runs
            .iter()
            .map(|r| r.main_axis_extent)
            .fold(0.0_f64, f64::max);

        let container = self.constrain_size(&constraints, max_run_main, total_cross);

        Ok(WrapSizes {
            container,
            runs,
            child_sizes,
        })
    }

    /// Visits the same offsets for committed layout and hypothetical baseline queries.
    fn visit_offsets(
        &self,
        sized: &WrapSizes,
        mut visit: impl FnMut(usize, Offset) -> flui_rendering::RenderResult<()>,
    ) -> flui_rendering::RenderResult<()> {
        let runs = &sized.runs;
        if runs.is_empty() {
            return Ok(());
        }
        let container_main = self.main_extent(sized.container);
        let container_cross = self.cross_extent(sized.container);
        let (flip_main, flip_cross) = self.axes_flipped();
        let num_runs = runs.len();
        let total_cross: f64 = runs.iter().map(|run| run.cross_axis_extent).sum::<f64>()
            + self.run_spacing * num_runs.saturating_sub(1) as f64;
        let (mut cross_cursor, run_gap) = distribute_space(
            self.run_alignment,
            (container_cross - total_cross).max(0.0),
            self.run_spacing,
            num_runs,
            flip_cross,
        );
        let cross_alignment = match (self.cross_axis_alignment, flip_cross) {
            (WrapCrossAlignment::Start, true) => WrapCrossAlignment::End,
            (WrapCrossAlignment::End, true) => WrapCrossAlignment::Start,
            (alignment, _) => alignment,
        };
        for run_position in 0..num_runs {
            let run = &runs[if flip_cross {
                num_runs - 1 - run_position
            } else {
                run_position
            }];
            let (mut main_cursor, child_gap) = distribute_space(
                self.alignment,
                (container_main - run.main_axis_extent).max(0.0),
                self.spacing,
                run.child_count,
                flip_main,
            );
            let run_end = run.first_child_index + run.child_count;
            for position_in_run in 0..run.child_count {
                let index = if flip_main {
                    run_end - 1 - position_in_run
                } else {
                    run.first_child_index + position_in_run
                };
                let child_size = sized.child_sizes[index];
                let cross_offset = cross_axis_child_offset(
                    cross_alignment,
                    run.cross_axis_extent,
                    self.cross_extent(child_size),
                );
                visit(
                    index,
                    self.make_offset(main_cursor, cross_cursor + cross_offset),
                )?;
                main_cursor += self.main_extent(child_size) + child_gap;
            }
            cross_cursor += run.cross_axis_extent + run_gap;
        }
        Ok(())
    }

    // ── Intrinsics simulation helper ──────────────────────────────────────────

    /// Simulate the run-building loop at `max_main` using each child's
    /// max-intrinsic main extent as a proxy size and return the resulting
    /// total cross-axis extent.
    ///
    /// This is an approximation (a dry layout would be exact), but it
    /// gives reasonable intrinsic values.
    fn simulate_wrap_cross(
        &self,
        max_main: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let child_count = ctx.child_count();
        if child_count == 0 {
            return Ok(0.0);
        }

        let mut total_cross = 0.0_f64;
        let mut run_main = 0.0_f64;
        let mut run_cross = 0.0_f64;
        let mut run_child_count = 0_usize;
        let mut num_runs = 0_usize;

        for i in 0..child_count {
            let (child_main, child_cross) = match self.direction {
                Axis::Horizontal => {
                    let w = ctx.child_max_intrinsic_width(i, f64::INFINITY)?;
                    let h = ctx.child_min_intrinsic_height(i, w)?;
                    (w, h)
                }
                Axis::Vertical => {
                    let h = ctx.child_max_intrinsic_height(i, f64::INFINITY)?;
                    let w = ctx.child_min_intrinsic_width(i, h)?;
                    (h, w)
                }
            };

            let needs_new_run = run_child_count > 0
                && run_main + child_main + self.spacing - max_main > PRECISION_TOLERANCE;

            if needs_new_run {
                if num_runs > 0 {
                    total_cross += self.run_spacing;
                }
                total_cross += run_cross;
                num_runs += 1;
                run_main = child_main;
                run_cross = child_cross;
                run_child_count = 1;
            } else {
                if run_child_count > 0 {
                    run_main += self.spacing;
                }
                run_main += child_main;
                run_cross = run_cross.max(child_cross);
                run_child_count += 1;
            }
        }

        // Flush the last run.
        if run_child_count > 0 {
            if num_runs > 0 {
                total_cross += self.run_spacing;
            }
            total_cross += run_cross;
        }

        Ok(total_cross)
    }
}

// ── Inspect ────────────────────────────────────────────────────────────

impl flui_foundation::inspect::Inspect for RenderWrap {
    fn kind(&self) -> &'static str {
        "RenderWrap"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("direction", &self.direction);
        out.field("alignment", &self.alignment);
        out.field("spacing", &self.spacing)
            .unit(flui_foundation::inspect::Unit::LogicalPx)
            .default(&0.0_f64);
        out.field("run_alignment", &self.run_alignment);
        out.field("run_spacing", &self.run_spacing)
            .unit(flui_foundation::inspect::Unit::LogicalPx)
            .default(&0.0_f64);
        out.field("cross_axis_alignment", &self.cross_axis_alignment);
        out.field("text_direction", &self.text_direction);
        out.field("vertical_direction", &self.vertical_direction)
            .default(&VerticalDirection::Down);
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl RenderWrap {
    /// Three-phase layout, returning the container's size with whether the
    /// content overflows it.
    ///
    /// **Phases 1-2** are delegated to the private `compute_runs` so that
    /// `compute_dry_layout` can reuse identical sizing logic.
    ///
    /// **Phase 3 — child positioning**: distribute
    /// free cross-axis space among runs via `run_alignment`, then distribute
    /// free main-axis space within each run via `alignment`, then place each
    /// child with its `cross_axis_alignment` offset within the run.
    fn lay_out(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<(Size, bool)> {
        let constraints = *ctx.constraints();
        let child_count = ctx.child_count();
        self.child_count = child_count;

        let sized = self.compute_runs(constraints, child_count, |i, c| ctx.layout_child(i, c))?;

        // Zero-child fast path: compute_runs already returns
        // constraints.smallest(), and nothing can overflow a wrap with no
        // children.
        if child_count == 0 {
            self.reported_baselines = [None; 2];
            return Ok((sized.container, false));
        }

        let container = sized.container;
        let container_main = self.main_extent(container);
        let container_cross = self.cross_extent(container);
        let runs = &sized.runs;

        // Overflow on either axis, where the free extent is what the container
        // has left after the children. `compute_runs` already constrained
        // `container`, so a negative free extent is exactly the case where the
        // constraint clamped the content. Only the cross axis reaches that
        // today: each child is laid out within the main-axis maximum
        // (`child_constraints`, and the walk refuses a size past its
        // constraints), and a run breaks before it passes that maximum by more
        // than the tolerance (`compute_runs`), so the main operand stands for
        // the rule, not for a layout a test can build.
        let content_main: f64 = runs
            .iter()
            .map(|run| run.main_axis_extent)
            .fold(0.0_f64, f64::max);
        let content_cross: f64 = runs.iter().map(|run| run.cross_axis_extent).sum::<f64>()
            + self.run_spacing * runs.len().saturating_sub(1) as f64;
        let overflows = content_main - container_main > PRECISION_TOLERANCE
            || content_cross - container_cross > PRECISION_TOLERANCE;

        let mut baselines: [Option<f64>; 2] = [None; 2];
        self.visit_offsets(&sized, |index, offset| {
            ctx.position_child(index, offset);
            for (slot, kind) in [TextBaseline::Alphabetic, TextBaseline::Ideographic]
                .into_iter()
                .enumerate()
            {
                if let Some(value) = ctx.child_distance_to_actual_baseline(index, kind)? {
                    let positioned = value + offset.dy;
                    if positioned.is_finite() {
                        baselines[slot] =
                            Some(baselines[slot].map_or(positioned, |old| old.min(positioned)));
                    }
                }
            }
            Ok(())
        })?;
        self.reported_baselines = baselines;

        Ok((container, overflows))
    }
}

// ── RenderBox impl ────────────────────────────────────────────────────────────

impl RenderBox for RenderWrap {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn inspect_layout(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("has_visual_overflow", &self.overflow.clips());
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        self.overflow.begin();
        let laid_out = self.lay_out(ctx);
        self.overflow.commit(ctx, laid_out)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        // Delegates entirely to compute_runs: sizing (Phases 1-2) is
        // identical to perform_layout; Phase 3 positioning is irrelevant
        // for a dry query.
        Ok(self
            .compute_runs(constraints, ctx.child_count(), |i, c| {
                ctx.child_dry_layout(i, c)
            })?
            .container)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(self.reported_baselines[match baseline {
            TextBaseline::Alphabetic => 0,
            TextBaseline::Ideographic => 1,
        }])
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        let sized = self.compute_runs(
            constraints,
            ctx.child_count(),
            |index, child_constraints| ctx.child_dry_layout(index, child_constraints),
        )?;
        let child_constraints = self.child_constraints(&constraints);
        let mut highest: Option<f64> = None;
        self.visit_offsets(&sized, |index, offset| {
            if let Some(value) = ctx.child_dry_baseline(index, child_constraints, baseline)? {
                let positioned = value + offset.dy;
                if positioned.is_finite() {
                    highest = Some(highest.map_or(positioned, |old| old.min(positioned)));
                }
            }
            Ok(())
        })?;
        Ok(highest)
    }

    // ── Intrinsic dimensions ──────────────────────────────────────────────────

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        match self.direction {
            // Worst case: every child on its own row → max of child min widths.
            Axis::Horizontal => {
                let n = ctx.child_count();
                (0..n)
                    .map(|i| ctx.child_min_intrinsic_width(i, f64::INFINITY))
                    .try_fold(0.0_f64, |max, value| Ok(max.max(value?)))
            }
            // Vertical: simulate column wrapping at the given height.
            Axis::Vertical => self.simulate_wrap_cross(height, ctx),
        }
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        match self.direction {
            // The width that admits every child in one run includes its gaps.
            Axis::Horizontal => (0..ctx.child_count()).try_fold(0.0, |extent, i| {
                let child = ctx.child_max_intrinsic_width(i, f64::INFINITY)?;
                Ok(extent + if i == 0 { 0.0 } else { self.spacing } + child)
            }),
            // Vertical: simulate column wrapping at the given height.
            Axis::Vertical => self.simulate_wrap_cross(height, ctx),
        }
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        match self.direction {
            // Horizontal: simulate row wrapping at the given width.
            Axis::Horizontal => self.simulate_wrap_cross(width, ctx),
            // Worst case: every child in its own column → max of child min heights.
            Axis::Vertical => {
                let n = ctx.child_count();
                (0..n)
                    .map(|i| ctx.child_min_intrinsic_height(i, f64::INFINITY))
                    .try_fold(0.0_f64, |max, value| Ok(max.max(value?)))
            }
        }
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        match self.direction {
            // Horizontal: simulate row wrapping at the given width.
            Axis::Horizontal => self.simulate_wrap_cross(width, ctx),
            Axis::Vertical => (0..ctx.child_count()).try_fold(0.0, |extent, i| {
                let child = ctx.child_max_intrinsic_height(i, f64::INFINITY)?;
                Ok(extent + if i == 0 { 0.0 } else { self.spacing } + child)
            }),
        }
    }

    // ── Hit testing ───────────────────────────────────────────────────────────

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        // A `Wrap` clips only when it
        // actually overflowed AND a behaviour was asked for — the default is
        // `Clip::None`, so the common case pushes no layer at all. That is the
        // opposite default from a viewport, and deliberately so: a viewport
        // exists to show a window onto larger content, while a wrap overflows
        // only when its constraints could not hold what it was given.
        if let Some(clip_rect) = self.overflow.clip(self.clip_behavior, ctx.size()) {
            ctx.with_clip_rect(clip_rect, self.clip_behavior, PaintContext::paint_children);
        } else {
            ctx.paint_children();
        }
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        self.overflow.clip(self.clip_behavior, size)
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }

        // Reverse paint order: the last child is painted on top.
        for i in (0..self.child_count).rev() {
            if ctx.hit_test_child_at_layout_offset(i) {
                return true;
            }
        }

        false
    }
}

// ── Unit tests ────────────────────────────────────────────────────────────────
