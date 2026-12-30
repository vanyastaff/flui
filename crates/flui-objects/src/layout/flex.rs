//! RenderFlex - lays out children in a row or column.

use std::ops::RangeInclusive;

use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::{Axis, Offset, Size};

use crate::VerticalDirection;

use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext,
    },
    parent_data::{FlexFit, FlexParentData},
    traits::{ContentFit, RenderBox, TextBaseline},
};

/// Direction of the flex layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a flex lays its children out along one of two axes"
)]
pub enum FlexDirection {
    /// Children are laid out horizontally (Row).
    #[default]
    Horizontal,
    /// Children are laid out vertically (Column).
    Vertical,
}

/// How children are aligned along the main axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum MainAxisAlignment {
    /// Children are placed at the start.
    #[default]
    Start,
    /// Children are placed at the end.
    End,
    /// Children are centered.
    Center,
    /// Space is distributed evenly between children.
    SpaceBetween,
    /// Space is distributed evenly around children.
    SpaceAround,
    /// Space is distributed evenly, including edges.
    SpaceEvenly,
}

pub use super::main_axis_size::MainAxisSize;

/// How children are aligned along the cross axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum CrossAxisAlignment {
    /// Children are aligned at the start.
    #[default]
    Start,
    /// Children are aligned at the end.
    End,
    /// Children are centered.
    Center,
    /// Children are stretched to fill the cross axis.
    Stretch,
    /// Align children by their text baselines (horizontal flex only).
    Baseline,
}

/// Inline child capacity before flex scratch buffers spill to the heap.
const INLINE_FLEX_CHILDREN: usize = 8;

type FlexVec<T> = smallvec::SmallVec<[T; INLINE_FLEX_CHILDREN]>;

#[derive(Clone, Copy, Debug)]
struct ChildFlexSpec {
    /// Normalized non-negative flex factor (`0` for inflexible or non-positive values).
    flex: i32,
    fit: FlexFit,
}

impl ChildFlexSpec {
    fn from_parent_data(parent_data: Option<&FlexParentData>) -> Self {
        parent_data.map_or(
            Self {
                flex: 0,
                fit: FlexFit::Loose,
            },
            |pd| Self {
                flex: pd.flex.unwrap_or(0).max(0),
                fit: pd.fit,
            },
        )
    }
}

/// What the children of a flex take across it: the largest of them, or the reach of those on a
/// shared baseline above it and below it.
#[derive(Clone, Copy, Debug, Default)]
struct CrossExtent {
    largest: f64,
    /// The greatest ascent and the greatest descent, once a child has a baseline.
    around_line: Option<(f64, f64)>,
}

impl CrossExtent {
    /// Takes in a child `cross` long, `baseline` from its start where it is aligned on one.
    fn take(&mut self, cross: f64, baseline: Option<f64>) {
        self.largest = self.largest.max(cross);
        if let Some(ascent) = baseline {
            let descent = cross - ascent;
            self.around_line = Some(
                self.around_line
                    .map_or((ascent, descent), |(above, below)| {
                        (above.max(ascent), below.max(descent))
                    }),
            );
        }
    }

    fn extent(self) -> f64 {
        self.around_line.map_or(self.largest, |(above, below)| {
            self.largest.max(above + below)
        })
    }
}

/// Intermediate result of the flex sizing pass, shared between
/// `perform_layout` (which continues to positioning) and
/// `compute_dry_layout` / `compute_dry_baseline` (which only need size /
/// child baselines respectively).
struct FlexSizes {
    /// Constrained container size.
    size: Size,
    /// Per-child sized extents, indexed `0..child_count`.
    child_sizes: FlexVec<Size>,
    /// Sum of every child's main-axis size plus all inter-child spacing.
    /// Needed by `perform_layout` to compute free-space distribution.
    total_main: f64,
    /// The `BoxConstraints` passed to `measure` for each child when
    /// `track_constraints` is requested (`compute_dry_baseline`); empty on the
    /// live and dry-size paths.
    child_constraints: FlexVec<BoxConstraints>,
    /// Each child's distance to `self.text_baseline`, as reported right after
    /// it was measured (`None` for a child with no such baseline, and empty
    /// unless the flex is baseline-aligned).
    ///
    /// Sizing needs these (a baseline-aligned child contributes ascent +
    /// descent to the cross extent, not its raw cross size), and positioning
    /// needs the same values; they are collected once here so the two agree by
    /// construction and each child is queried once.
    alignment_baselines: FlexVec<Option<f64>>,
}

/// A render object that lays out children in a flex layout (row or column).
///
/// Flex factors allocate the remaining main-axis space after measuring inflexible
/// children. Both axis directions resolve alignment and child positioning.
///
/// # Example
///
/// ```
/// use flui_objects::{CrossAxisAlignment, MainAxisAlignment, RenderFlex};
///
/// // Horizontal row
/// let row = RenderFlex::row();
/// assert!(row.is_horizontal());
///
/// // Vertical column with center alignment
/// let column = RenderFlex::column()
///     .with_main_axis_alignment(MainAxisAlignment::Center)
///     .with_cross_axis_alignment(CrossAxisAlignment::Center);
/// assert!(column.is_vertical());
/// ```
#[derive(Debug, Clone)]
pub struct RenderFlex {
    /// Direction of layout.
    direction: FlexDirection,
    /// Main axis alignment.
    main_axis_alignment: MainAxisAlignment,
    /// How much main-axis space the container claims.
    main_axis_size: MainAxisSize,
    /// Cross axis alignment.
    cross_axis_alignment: CrossAxisAlignment,
    /// Resolves which physical edge `Start`/`End` mean, and which order
    /// children are laid out in.
    ///
    /// A horizontal flex (`Row`) consults this for its **main** axis: under
    /// `Rtl` children are laid out right-to-left. A vertical flex (`Column`)
    /// consults this for its **cross** axis instead — its main axis is
    /// governed by `VerticalDirection`. Defaults to `Ltr`, matching every
    /// other FLUI render object that has no ambient `Directionality` to fall
    /// back on.
    text_direction: TextDirection,
    /// Resolves the vertical axis's start edge, whether main or cross.
    vertical_direction: VerticalDirection,
    /// Baseline kind used when [`CrossAxisAlignment::Baseline`] is selected.
    text_baseline: TextBaseline,
    /// Spacing between children.
    spacing: f64,
    /// Number of children (tracked for hit testing).
    child_count: usize,
    /// Baseline eagerly recorded during `perform_layout` for both
    /// [`TextBaseline`] kinds, served by `compute_distance_to_actual_baseline`.
    ///
    /// Index 0 = `Alphabetic`, index 1 = `Ideographic` (see [`baseline_kind_index`]).
    ///
    /// - Horizontal flex: minimum of `child_baseline + child_offset.dy` over
    ///   all children (the highest baseline).
    /// - Vertical flex: first child in list order that has a baseline.
    ///
    /// Recorded for both kinds, so the querying parent can choose. Reset to `[None; 2]` on layout when no
    /// children are present or none report a baseline.
    reported_baselines: [Option<f64>; 2],
}

impl Default for RenderFlex {
    fn default() -> Self {
        Self {
            direction: FlexDirection::Horizontal,
            main_axis_alignment: MainAxisAlignment::Start,
            main_axis_size: MainAxisSize::Max,
            cross_axis_alignment: CrossAxisAlignment::Start,
            text_direction: TextDirection::Ltr,
            vertical_direction: VerticalDirection::Down,
            text_baseline: TextBaseline::Alphabetic,
            spacing: 0.0,
            child_count: 0,
            reported_baselines: [None; 2],
        }
    }
}

impl RenderFlex {
    /// Creates a new flex with default settings (horizontal).
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates axis and direction configuration without replacing layout
    /// caches.
    pub fn update_directions(
        &mut self,
        direction: FlexDirection,
        text_direction: TextDirection,
        text_baseline: TextBaseline,
    ) -> flui_rendering::RenderUpdateImpact {
        let changed = self.direction != direction
            || self.text_direction != text_direction
            || self.text_baseline != text_baseline;
        self.direction = direction;
        self.text_direction = text_direction;
        self.text_baseline = text_baseline;
        if changed {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// Updates alignment, sizing, and spacing without replacing layout caches.
    pub fn update_layout_configuration(
        &mut self,
        main_axis_alignment: MainAxisAlignment,
        main_axis_size: MainAxisSize,
        cross_axis_alignment: CrossAxisAlignment,
        spacing: f64,
    ) -> flui_rendering::RenderUpdateImpact {
        let changed = self.main_axis_alignment != main_axis_alignment
            || self.main_axis_size != main_axis_size
            || self.cross_axis_alignment != cross_axis_alignment
            || self.spacing != finite_spacing(spacing);
        self.main_axis_alignment = main_axis_alignment;
        self.main_axis_size = main_axis_size;
        self.cross_axis_alignment = cross_axis_alignment;
        self.spacing = finite_spacing(spacing);
        if changed {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// Creates a horizontal flex (Row).
    pub fn row() -> Self {
        Self {
            direction: FlexDirection::Horizontal,
            ..Default::default()
        }
    }

    /// Creates a vertical flex (Column).
    pub fn column() -> Self {
        Self {
            direction: FlexDirection::Vertical,
            ..Default::default()
        }
    }

    /// Sets the main axis alignment.
    pub fn with_main_axis_alignment(mut self, alignment: MainAxisAlignment) -> Self {
        self.main_axis_alignment = alignment;
        self
    }

    /// Builder: set the main-axis size policy.
    pub fn with_main_axis_size(mut self, size: MainAxisSize) -> Self {
        self.main_axis_size = size;
        self
    }

    /// Sets the cross axis alignment.
    pub fn with_cross_axis_alignment(mut self, alignment: CrossAxisAlignment) -> Self {
        self.cross_axis_alignment = alignment;
        self
    }

    /// Sets the text baseline used for [`CrossAxisAlignment::Baseline`].
    pub fn with_text_baseline(mut self, baseline: TextBaseline) -> Self {
        self.text_baseline = baseline;
        self
    }

    /// Sets the ambient text direction that resolves `Start`/`End` and child
    /// order: a horizontal flex (`Row`) flips its main axis under `Rtl`; a
    /// vertical flex (`Column`) flips its cross axis instead. Defaults to
    /// `Ltr`.
    pub fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = text_direction;
        self
    }

    /// Sets the vertical start edge. Defaults to [`VerticalDirection::Down`].
    #[must_use]
    pub fn with_vertical_direction(mut self, direction: VerticalDirection) -> Self {
        self.vertical_direction = direction;
        self
    }

    /// Updates the vertical axis and invalidates layout when its direction changes.
    pub fn set_vertical_direction(
        &mut self,
        direction: VerticalDirection,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.vertical_direction == direction {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.vertical_direction = direction;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Sets the spacing between children.
    ///
    /// Negative spacing pulls each child back over the one before it. A NaN
    /// or infinite spacing lays out as none.
    pub fn with_spacing(mut self, spacing: f64) -> Self {
        self.spacing = finite_spacing(spacing);
        self
    }

    /// Returns the direction.
    pub fn direction(&self) -> FlexDirection {
        self.direction
    }

    /// Returns true if this is a horizontal layout.
    pub fn is_horizontal(&self) -> bool {
        self.direction == FlexDirection::Horizontal
    }

    /// Returns true if this is a vertical layout.
    pub fn is_vertical(&self) -> bool {
        self.direction == FlexDirection::Vertical
    }

    /// Returns the ambient text direction used to resolve `Start`/`End`.
    pub fn text_direction(&self) -> TextDirection {
        self.text_direction
    }

    /// Whether the main axis is laid out and iterated in reverse.
    ///
    /// Horizontal order follows text direction; vertical order follows the
    /// configured vertical direction.
    fn flip_main_axis(&self) -> bool {
        match self.direction {
            FlexDirection::Horizontal => self.text_direction.is_rtl(),
            FlexDirection::Vertical => self.vertical_direction == VerticalDirection::Up,
        }
    }

    /// Whether the cross axis's `Start`/`End` offsets are swapped.
    ///
    /// The cross axis uses the direction perpendicular to the main axis.
    fn flip_cross_axis(&self) -> bool {
        match self.direction {
            FlexDirection::Horizontal => self.vertical_direction == VerticalDirection::Up,
            FlexDirection::Vertical => self.text_direction.is_rtl(),
        }
    }

    /// Extracts main axis extent from a size.
    fn main_size(&self, size: Size) -> f64 {
        match self.direction {
            FlexDirection::Horizontal => size.width,
            FlexDirection::Vertical => size.height,
        }
    }

    /// Extracts cross axis extent from a size.
    fn cross_size(&self, size: Size) -> f64 {
        match self.direction {
            FlexDirection::Horizontal => size.height,
            FlexDirection::Vertical => size.width,
        }
    }

    /// Creates an offset from main and cross values.
    fn offset(&self, main: f64, cross: f64) -> Offset {
        match self.direction {
            FlexDirection::Horizontal => Offset::new(main, cross),
            FlexDirection::Vertical => Offset::new(cross, main),
        }
    }

    /// Creates a size from main and cross values.
    fn size_from_main_cross(&self, main: f64, cross: f64) -> Size {
        match self.direction {
            FlexDirection::Horizontal => Size::new(main, cross),
            FlexDirection::Vertical => Size::new(cross, main),
        }
    }

    /// Main-axis intrinsic fold: flex children contribute via the largest
    /// per-flex-unit size; inflexible children sum directly.
    fn fold_main_axis_intrinsics(
        &self,
        ctx: &mut BoxIntrinsicsContext<'_>,
        cross_extent: f64,
        mut child_size: impl FnMut(
            &mut BoxIntrinsicsContext<'_>,
            usize,
            f64,
        ) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<f64> {
        let child_count = ctx.child_count();
        if child_count == 0 {
            return Ok(0.0);
        }

        let spacing_total = self.spacing * (child_count.saturating_sub(1)) as f64;
        let mut total_flex = 0_i64;
        let mut inflexible_space = spacing_total;
        let mut max_flex_fraction = 0.0_f64;

        for i in 0..child_count {
            let flex = ctx.child_flex(i);
            if flex > 0 {
                total_flex += i64::from(flex);
                let size = child_size(ctx, i, cross_extent)?;
                max_flex_fraction = max_flex_fraction.max(size / f64::from(flex));
            } else {
                inflexible_space += child_size(ctx, i, cross_extent)?;
            }
        }

        Ok(max_flex_fraction * total_flex as f64 + inflexible_space)
    }

    /// Folds child intrinsics along the cross axis, subtracting inflexible
    /// children's main intrinsics and inter-child spacing from a finite
    /// `main_extent` before dividing the remaining main space across flexible
    /// children in proportion to their flex factors.
    ///
    /// The answer is the largest child, or in a row aligned on its baselines
    /// the reach above the shared line and below it, as [`Self::compute_sizes`]
    /// takes them.
    fn fold_cross_axis_intrinsics(
        &self,
        ctx: &mut BoxIntrinsicsContext<'_>,
        main_extent: f64,
        mut child_max_main: impl FnMut(
            &mut BoxIntrinsicsContext<'_>,
            usize,
            f64,
        ) -> flui_rendering::RenderResult<f64>,
        mut child_cross: impl FnMut(
            &mut BoxIntrinsicsContext<'_>,
            usize,
            f64,
        ) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<f64> {
        let child_count = ctx.child_count();
        let baseline_aligned = self.is_baseline_aligned();
        let mut across = CrossExtent::default();
        // The child `child_main` long, whose layout gives it `main` to take.
        let mut take = |ctx: &mut BoxIntrinsicsContext<'_>,
                        i: usize,
                        child_main: f64,
                        main: RangeInclusive<f64>|
         -> flui_rendering::RenderResult<()> {
            let cross = child_cross(ctx, i, child_main)?;
            let baseline = if baseline_aligned {
                let given = BoxConstraints::new(*main.start(), *main.end(), 0.0, f64::INFINITY);
                ctx.child_dry_baseline(i, given, self.text_baseline)?
            } else {
                None
            };
            across.take(cross, baseline);
            Ok(())
        };

        if main_extent.is_finite() {
            let mut allocated_main = self.spacing * (child_count.saturating_sub(1)) as f64;
            let mut total_flex = 0_i64;
            for i in 0..child_count {
                let flex = ctx.child_flex(i);
                if flex > 0 {
                    total_flex += i64::from(flex);
                } else {
                    let child_main = child_max_main(ctx, i, f64::INFINITY)?;
                    allocated_main += child_main;
                    take(ctx, i, child_main, 0.0..=f64::INFINITY)?;
                }
            }
            let free_main = (main_extent - allocated_main).max(0.0);
            for i in 0..child_count {
                let flex = ctx.child_flex(i);
                if flex > 0 {
                    let child_main = free_main * (f64::from(flex) / total_flex as f64);
                    let least = match ctx.child_parent_data_as::<FlexParentData>(i) {
                        Some(data) if data.fit == FlexFit::Loose => 0.0,
                        _ => child_main,
                    };
                    take(ctx, i, child_main, least..=child_main)?;
                }
            }
        } else {
            for i in 0..child_count {
                take(ctx, i, f64::INFINITY, 0.0..=f64::INFINITY)?;
            }
        }

        Ok(across.extent())
    }

    /// Whether children are positioned by their baselines — only ever true for
    /// a horizontal flex, since a column has no shared baseline to align to.
    ///
    /// Gates both the baseline queries during sizing and the cross-axis
    /// offset formula.
    fn is_baseline_aligned(&self) -> bool {
        self.cross_axis_alignment == CrossAxisAlignment::Baseline
            && self.direction == FlexDirection::Horizontal
    }

    /// Core two-pass flex sizing algorithm shared by `perform_layout`,
    /// `compute_dry_layout`, and `compute_dry_baseline`.
    ///
    /// Takes incoming `constraints`, normalized per-child `specs`
    /// (`specs.len() == child_count`), `track_constraints` (true only when
    /// `compute_dry_baseline` needs the per-child `BoxConstraints` back), and a
    /// `measure` callback returning the child's size for given `BoxConstraints`
    /// together with its distance to `self.text_baseline` at that size.
    /// Positioning happens separately in [`Self::compute_child_offsets`].
    ///
    /// The callback returns the baseline alongside the size because a
    /// baseline-aligned child's contribution to the cross extent is its ascent
    /// and descent, not its raw cross size, so the baseline is queried
    /// immediately after laying the child out. Callers that are not
    /// baseline-aligned return `None` (see [`Self::is_baseline_aligned`]).
    fn compute_sizes(
        &self,
        constraints: BoxConstraints,
        specs: &[ChildFlexSpec],
        track_constraints: bool,
        mut measure: impl FnMut(
            usize,
            BoxConstraints,
        ) -> flui_rendering::RenderResult<(Size, Option<f64>)>,
    ) -> flui_rendering::RenderResult<FlexSizes> {
        let child_count = specs.len();

        // ── Zero-child fast path ──────────────────────────────────────────────
        // The ideal main size is the max main extent when MainAxisSize::Max
        // and the main axis is bounded; otherwise collapse both axes.
        if child_count == 0 {
            let max_main = match self.direction {
                FlexDirection::Horizontal => constraints.max_width,
                FlexDirection::Vertical => constraints.max_height,
            };
            let ideal_main = if self.main_axis_size == MainAxisSize::Max && max_main.is_finite() {
                max_main
            } else {
                0.0
            };
            let size = match self.direction {
                FlexDirection::Horizontal => Size::new(ideal_main, 0.0),
                FlexDirection::Vertical => Size::new(0.0, ideal_main),
            };
            return Ok(FlexSizes {
                size: constraints.constrain(size),
                child_sizes: FlexVec::new(),
                total_main: 0.0,
                child_constraints: FlexVec::new(),
                alignment_baselines: FlexVec::new(),
            });
        }

        // ── Cross-axis policy ─────────────────────────────────────────────────
        // Stretch tightens the cross axis to max when it is bounded; all
        // other alignments loosen the cross.
        let stretch = self.cross_axis_alignment == CrossAxisAlignment::Stretch;
        let cross_max = match self.direction {
            FlexDirection::Horizontal => constraints.max_height,
            FlexDirection::Vertical => constraints.max_width,
        };
        let (child_cross_min, child_cross_max) = if stretch && cross_max.is_finite() {
            (cross_max, cross_max)
        } else {
            (0.0, cross_max)
        };

        // Non-flex children get an unbounded main axis.
        let non_flex_constraints = match self.direction {
            FlexDirection::Horizontal => {
                BoxConstraints::new(0.0, f64::INFINITY, child_cross_min, child_cross_max)
            }
            FlexDirection::Vertical => {
                BoxConstraints::new(child_cross_min, child_cross_max, 0.0, f64::INFINITY)
            }
        };

        let mut child_constraints = if track_constraints {
            smallvec::smallvec![non_flex_constraints; child_count]
        } else {
            FlexVec::new()
        };

        // ── Pass 1: size inflexible children ─────────────────────────────────
        let total_flex: i64 = specs.iter().map(|spec| i64::from(spec.flex)).sum();
        let mut child_sizes: FlexVec<Size> = smallvec::smallvec![Size::ZERO; child_count];
        let mut inflexible_main = 0.0;
        let mut flex_main = 0.0;
        let baseline_aligned = self.is_baseline_aligned();
        let mut alignment_baselines = if baseline_aligned {
            smallvec::smallvec![None; child_count]
        } else {
            FlexVec::new()
        };
        let mut across = CrossExtent::default();

        for (i, spec) in specs.iter().enumerate() {
            if spec.flex == 0 {
                let (child_size, baseline) = measure(i, non_flex_constraints)?;
                child_sizes[i] = child_size;
                if baseline_aligned {
                    alignment_baselines[i] = baseline;
                }
                inflexible_main += self.main_size(child_size);
                across.take(self.cross_size(child_size), baseline);
            }
        }

        let total_spacing = self.spacing * (child_count - 1) as f64;
        inflexible_main += total_spacing;

        // Flex factors are meaningful only when the main axis is bounded. Under an unbounded main, flex children are
        // treated as inflexible (tight or zero allocation would collapse them).
        let max_main = match self.direction {
            FlexDirection::Horizontal => constraints.max_width,
            FlexDirection::Vertical => constraints.max_height,
        };
        let can_flex = max_main.is_finite();

        if !can_flex && total_flex > 0 {
            for (i, spec) in specs.iter().enumerate() {
                if spec.flex > 0 {
                    let (child_size, baseline) = measure(i, non_flex_constraints)?;
                    child_sizes[i] = child_size;
                    if baseline_aligned {
                        alignment_baselines[i] = baseline;
                    }
                    inflexible_main += self.main_size(child_size);
                    across.take(self.cross_size(child_size), baseline);
                }
            }
        }

        let remaining = if can_flex {
            (max_main - inflexible_main).max(0.0)
        } else {
            0.0
        };

        // ── Pass 2: size flex children ────────────────────────────────────────
        if can_flex && total_flex > 0 {
            for (i, spec) in specs.iter().enumerate() {
                if spec.flex > 0 {
                    let allocated = remaining * (f64::from(spec.flex) / total_flex as f64);
                    let allocated_constraints = match (self.direction, spec.fit) {
                        (FlexDirection::Horizontal, FlexFit::Tight) => BoxConstraints::new(
                            allocated,
                            allocated,
                            child_cross_min,
                            child_cross_max,
                        ),
                        (FlexDirection::Horizontal, FlexFit::Loose) => {
                            BoxConstraints::new(0.0, allocated, child_cross_min, child_cross_max)
                        }
                        (FlexDirection::Vertical, FlexFit::Tight) => BoxConstraints::new(
                            child_cross_min,
                            child_cross_max,
                            allocated,
                            allocated,
                        ),
                        (FlexDirection::Vertical, FlexFit::Loose) => {
                            BoxConstraints::new(child_cross_min, child_cross_max, 0.0, allocated)
                        }
                    };
                    if track_constraints {
                        child_constraints[i] = allocated_constraints;
                    }
                    let (child_size, baseline) = measure(i, allocated_constraints)?;
                    child_sizes[i] = child_size;
                    if baseline_aligned {
                        alignment_baselines[i] = baseline;
                    }
                    flex_main += self.main_size(child_size);
                    across.take(self.cross_size(child_size), baseline);
                }
            }
        }

        // ── Container size ────────────────────────────────────────────────────
        let total_main = inflexible_main + flex_main;

        // MainAxisSize::Max claims the full bounded main extent; Min
        // shrink-wraps.
        let ideal_main = if can_flex && self.main_axis_size == MainAxisSize::Max {
            max_main
        } else {
            total_main
        };
        let main_extent = match self.direction {
            FlexDirection::Horizontal => constraints.constrain_width(ideal_main),
            FlexDirection::Vertical => constraints.constrain_height(ideal_main),
        };
        let cross_extent = match self.direction {
            FlexDirection::Horizontal => constraints.constrain_height(across.extent()),
            FlexDirection::Vertical => constraints.constrain_width(across.extent()),
        };

        Ok(FlexSizes {
            size: self.size_from_main_cross(main_extent, cross_extent),
            child_sizes,
            total_main,
            child_constraints,
            alignment_baselines,
        })
    }

    /// Compute each child's absolute `Offset` within the flex box.
    ///
    /// Takes `flex_sizes` from a prior sizing pass and per-child
    /// `alignment_baselines` (the `self.text_baseline` distance for each child,
    /// used only when [`CrossAxisAlignment::Baseline`] is active on a horizontal
    /// flex; pass `&[]` or an all-`None` slice otherwise).
    ///
    /// Shared between `perform_layout` (live baselines) and
    /// `compute_dry_baseline` (dry baselines) so both paths use one
    /// positioning calculation.
    ///
    /// The returned `FlexVec` is parallel to `flex_sizes.child_sizes`.
    fn compute_child_offsets(
        &self,
        flex_sizes: &FlexSizes,
        alignment_baselines: &[Option<f64>],
    ) -> FlexVec<Offset> {
        let child_count = flex_sizes.child_sizes.len();
        if child_count == 0 {
            return FlexVec::new();
        }

        let main_extent = self.main_size(flex_sizes.size);
        let cross_extent = self.cross_size(flex_sizes.size);
        // Clamp free_space to zero so overflowing rows do not shift children
        // by negative offsets under End/Center/Space*.
        let free_space = (main_extent - flex_sizes.total_main).max(0.0);

        // `End`'s leading space is `Start`'s formula with the flip inverted,
        // which is equivalent to swapping Start/End up front and reusing one
        // formula table below. Center/SpaceAround/SpaceEvenly are symmetric, so
        // flipping never changes their case. SpaceBetween is symmetric from two
        // children on; a lone child has nothing to share the space with and
        // stands where `Start` puts it.
        let flip_main_axis = self.flip_main_axis();
        let effective_main_axis_alignment = match (self.main_axis_alignment, flip_main_axis) {
            (MainAxisAlignment::Start, true) => MainAxisAlignment::End,
            (MainAxisAlignment::End, true) => MainAxisAlignment::Start,
            (MainAxisAlignment::SpaceBetween, true) if child_count < 2 => MainAxisAlignment::End,
            (alignment, _) => alignment,
        };

        let (leading_space, between_space) = match effective_main_axis_alignment {
            MainAxisAlignment::Start => (0.0, 0.0),
            MainAxisAlignment::End => (free_space, 0.0),
            MainAxisAlignment::Center => (free_space / 2.0, 0.0),
            MainAxisAlignment::SpaceBetween => {
                if child_count > 1 {
                    (0.0, free_space / (child_count - 1) as f64)
                } else {
                    (0.0, 0.0)
                }
            }
            MainAxisAlignment::SpaceAround => {
                let space = free_space / child_count as f64;
                (space / 2.0, space)
            }
            MainAxisAlignment::SpaceEvenly => {
                let space = free_space / (child_count + 1) as f64;
                (space, space)
            }
        };

        // Same Start/End swap for the cross axis (`flip_cross_axis`); unlike
        // the main axis this never reorders children, it only changes which
        // physical edge each child's own offset is measured from.
        let effective_cross_axis_alignment =
            match (self.cross_axis_alignment, self.flip_cross_axis()) {
                (CrossAxisAlignment::Start, true) => CrossAxisAlignment::End,
                (CrossAxisAlignment::End, true) => CrossAxisAlignment::Start,
                (alignment, _) => alignment,
            };

        // Baseline cross-axis alignment applies to rows only.
        // Find the maximum alignment-baseline distance — all children shift down
        // so their baselines land on the same horizontal level.
        let max_alignment_baseline = if self.direction == FlexDirection::Horizontal
            && self.cross_axis_alignment == CrossAxisAlignment::Baseline
        {
            alignment_baselines
                .iter()
                .filter_map(|&b| b)
                .reduce(f64::max)
        } else {
            None
        };

        // When `flip_main_axis` the offset loop walks from the last child
        // backwards, instead of the usual first-child-forward order — the
        // visual placement order
        // reverses under RTL even though each child's own offset is still
        // measured in the same local (always-increasing-rightward) coordinate
        // space. `offsets` is written by real child index so the caller sees
        // one `Offset` per child regardless of visiting order.
        // `step` counts placement positions along the main axis; `i` is the
        // real child index occupying that position — the same sequence for
        // both orders, derived rather than boxed behind `dyn Iterator` so
        // this layout path stays allocation- and dispatch-free.
        let mut offsets: FlexVec<Offset> = smallvec::smallvec![Offset::ZERO; child_count];

        let mut main_offset = leading_space;
        for step in 0..child_count {
            let i = if flip_main_axis {
                child_count - 1 - step
            } else {
                step
            };
            let child_size = flex_sizes.child_sizes[i];

            let cross_offset = match effective_cross_axis_alignment {
                CrossAxisAlignment::Start | CrossAxisAlignment::Stretch => 0.0,
                CrossAxisAlignment::End => cross_extent - self.cross_size(child_size),
                CrossAxisAlignment::Center => (cross_extent - self.cross_size(child_size)) / 2.0,
                CrossAxisAlignment::Baseline => max_alignment_baseline.map_or(0.0, |max_dist| {
                    alignment_baselines
                        .get(i)
                        .copied()
                        .flatten()
                        .map_or(0.0, |child_dist| max_dist - child_dist)
                }),
            };

            offsets[i] = self.offset(main_offset, cross_offset);
            main_offset += self.main_size(child_size) + self.spacing + between_space;
        }

        offsets
    }
}

/// Maps a [`TextBaseline`] kind to an index into `[Option<f64>; 2]` arrays
/// such as [`RenderFlex::reported_baselines`].
///
/// Index 0 is alphabetic, 1 is ideographic.
fn baseline_kind_index(baseline: TextBaseline) -> usize {
    match baseline {
        TextBaseline::Alphabetic => 0,
        TextBaseline::Ideographic => 1,
    }
}

impl flui_foundation::inspect::Inspect for RenderFlex {
    fn kind(&self) -> &'static str {
        "RenderFlex"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("direction", &self.direction);
        out.field("main_axis_alignment", &self.main_axis_alignment);
        out.field("main_axis_size", &self.main_axis_size)
            .default(&MainAxisSize::Max);
        out.field("cross_axis_alignment", &self.cross_axis_alignment);
        if self.cross_axis_alignment == CrossAxisAlignment::Baseline {
            out.field("text_baseline", &self.text_baseline);
        }
        out.field("text_direction", &self.text_direction);
        out.field("spacing", &self.spacing)
            .unit(flui_foundation::inspect::Unit::LogicalPx)
            .default(&0.0_f64);
    }
}
impl RenderBox for RenderFlex {
    type Arity = Variable;
    type ParentData = FlexParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, FlexParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        let child_count = ctx.child_count();

        // Collect normalized flex factors and fits inline on the stack for <= 8 children.
        let mut specs: FlexVec<ChildFlexSpec> = FlexVec::with_capacity(child_count);
        for i in 0..child_count {
            specs.push(ChildFlexSpec::from_parent_data(ctx.child_parent_data(i)));
        }

        // Only queried when the flex is baseline-aligned; empty otherwise.
        let baseline_aligned = self.is_baseline_aligned();
        let text_baseline = self.text_baseline;
        let flex_sizes = self.compute_sizes(constraints, &specs, false, |i, c| {
            let child_size = ctx.layout_child(i, c)?;
            let baseline = baseline_aligned
                .then(|| ctx.child_distance_to_actual_baseline(i, text_baseline))
                .transpose()?
                .flatten();
            Ok((child_size, baseline))
        })?;

        // Zero-child case: no positioning loop needed.
        if child_count == 0 {
            self.child_count = 0;
            self.reported_baselines = [None; 2];
            return Ok(flex_sizes.size);
        }

        // ── Positioning & baseline collection pass ───────────────────────────
        let alignment_baselines = &flex_sizes.alignment_baselines;
        let child_offsets = self.compute_child_offsets(&flex_sizes, alignment_baselines);
        let mut reported_baselines: [Option<f64>; 2] = [None; 2];

        for (i, &child_offset) in child_offsets.iter().enumerate() {
            // Record the flex's own baseline for both kinds before mutating
            // self or child positions so an early error leaves self untouched.
            // Horizontal: highest = minimum; Vertical: first child in list order.
            let offset_dy = child_offset.dy;
            for kind in [TextBaseline::Alphabetic, TextBaseline::Ideographic] {
                let kind_index = baseline_kind_index(kind);
                let child_baseline = if kind == self.text_baseline && baseline_aligned {
                    alignment_baselines[i]
                } else {
                    ctx.child_distance_to_actual_baseline(i, kind)?
                };

                // A sum that overflows is no baseline, as in Stack and Wrap.
                if let Some(candidate) = child_baseline
                    .map(|distance| distance + offset_dy)
                    .filter(|candidate| candidate.is_finite())
                {
                    let slot = &mut reported_baselines[kind_index];
                    match self.direction {
                        FlexDirection::Horizontal => {
                            *slot = Some(slot.map_or(candidate, |current| current.min(candidate)));
                        }
                        FlexDirection::Vertical => {
                            if slot.is_none() {
                                *slot = Some(candidate);
                            }
                        }
                    }
                }
            }
        }

        for (i, &child_offset) in child_offsets.iter().enumerate() {
            ctx.position_child(i, child_offset);
        }
        self.child_count = child_count;
        self.reported_baselines = reported_baselines;

        Ok(flex_sizes.size)
    }

    fn content_fit(&self, _size: Size) -> ContentFit {
        ContentFit::HoldsChildren
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        let child_count = ctx.child_count();

        let mut specs: FlexVec<ChildFlexSpec> = FlexVec::with_capacity(child_count);
        for i in 0..child_count {
            specs.push(ChildFlexSpec::from_parent_data(
                ctx.child_parent_data_as::<FlexParentData>(i),
            ));
        }

        let baseline_aligned = self.is_baseline_aligned();
        let text_baseline = self.text_baseline;
        Ok(self
            .compute_sizes(constraints, &specs, false, |i, c| {
                let child_size = ctx.child_dry_layout(i, c)?;
                let baseline = baseline_aligned
                    .then(|| ctx.child_dry_baseline(i, c, text_baseline))
                    .transpose()?
                    .flatten();
                Ok((child_size, baseline))
            })?
            .size)
    }

    /// Returns the flex's own baseline recorded during `perform_layout`.
    ///
    /// - Horizontal: the **highest** baseline across children — the minimum of
    ///   `child_baseline + child_offset.dy`.
    /// - Vertical: the **first** child baseline in list order —
    ///   `child_baseline + child_offset.dy`.
    ///
    /// Both kinds are recorded eagerly so the querying parent can choose.
    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(self.reported_baselines[baseline_kind_index(baseline)])
    }

    /// Dry-baseline equivalent of `compute_distance_to_actual_baseline`.
    ///
    /// Uses `ctx.child_dry_layout` + `ctx.child_dry_baseline` through the shared
    /// `compute_child_offsets` helper (flui-rendering ARCHITECTURE.md, reported baselines), so the offset/positioning
    /// math is not duplicated.  Applies the same horizontal/highest vs
    /// vertical/first formulas as the live path.
    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        let child_count = ctx.child_count();
        if child_count == 0 {
            return Ok(None);
        }

        let mut specs: FlexVec<ChildFlexSpec> = FlexVec::with_capacity(child_count);
        for i in 0..child_count {
            specs.push(ChildFlexSpec::from_parent_data(
                ctx.child_parent_data_as::<FlexParentData>(i),
            ));
        }

        let baseline_aligned = self.is_baseline_aligned();
        let text_baseline = self.text_baseline;
        let flex_sizes = self.compute_sizes(constraints, &specs, true, |i, c| {
            let child_size = ctx.child_dry_layout(i, c)?;
            let baseline = baseline_aligned
                .then(|| ctx.child_dry_baseline(i, c, text_baseline))
                .transpose()?
                .flatten();
            Ok((child_size, baseline))
        })?;

        let alignment_baselines = &flex_sizes.alignment_baselines;
        let child_offsets = self.compute_child_offsets(&flex_sizes, alignment_baselines);

        // Apply highest (horizontal) / first (vertical) formula to dry baselines.
        let mut reported = None::<f64>;

        for (i, &child_offset) in child_offsets.iter().enumerate() {
            let offset_dy = child_offset.dy;
            // Reuse alignment baseline for the matching kind (avoids a second call).
            let child_baseline = if baseline == self.text_baseline && baseline_aligned {
                alignment_baselines[i]
            } else {
                ctx.child_dry_baseline(i, flex_sizes.child_constraints[i], baseline)?
            };

            // A sum that overflows is no baseline, as in Stack and Wrap.
            if let Some(candidate) = child_baseline
                .map(|b| b + offset_dy)
                .filter(|candidate| candidate.is_finite())
            {
                match self.direction {
                    FlexDirection::Horizontal => {
                        reported =
                            Some(reported.map_or(candidate, |current| current.min(candidate)));
                    }
                    FlexDirection::Vertical => {
                        if reported.is_none() {
                            reported = Some(candidate);
                        }
                    }
                }
            }
        }

        Ok(reported)
    }

    // Closure is load-bearing: a `BoxIntrinsicsContext::child_*` method path is rejected
    // ("implementation of `FnMut` is not general enough" -- the fn item's ctx lifetime
    // is not higher-ranked), so the closure cannot be replaced by a method reference.
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "a `child_*` method path is rejected as `FnMut` not general enough because the fn item's ctx lifetime is not higher-ranked, so the closure is required"
    )]
    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        match self.direction {
            FlexDirection::Horizontal => {
                self.fold_main_axis_intrinsics(ctx, height, |ctx, i, e| {
                    ctx.child_min_intrinsic_width(i, e)
                })
            }
            FlexDirection::Vertical => self.fold_cross_axis_intrinsics(
                ctx,
                height,
                |ctx, i, e| ctx.child_max_intrinsic_height(i, e),
                |ctx, i, e| ctx.child_min_intrinsic_width(i, e),
            ),
        }
    }

    // Closure is load-bearing: a `BoxIntrinsicsContext::child_*` method path is rejected
    // ("implementation of `FnMut` is not general enough" -- the fn item's ctx lifetime
    // is not higher-ranked), so the closure cannot be replaced by a method reference.
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "a `child_*` method path is rejected as `FnMut` not general enough because the fn item's ctx lifetime is not higher-ranked, so the closure is required"
    )]
    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        match self.direction {
            FlexDirection::Horizontal => {
                self.fold_main_axis_intrinsics(ctx, height, |ctx, i, e| {
                    ctx.child_max_intrinsic_width(i, e)
                })
            }
            FlexDirection::Vertical => self.fold_cross_axis_intrinsics(
                ctx,
                height,
                |ctx, i, e| ctx.child_max_intrinsic_height(i, e),
                |ctx, i, e| ctx.child_max_intrinsic_width(i, e),
            ),
        }
    }

    // Closure is load-bearing: a `BoxIntrinsicsContext::child_*` method path is rejected
    // ("implementation of `FnMut` is not general enough" -- the fn item's ctx lifetime
    // is not higher-ranked), so the closure cannot be replaced by a method reference.
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "a `child_*` method path is rejected as `FnMut` not general enough because the fn item's ctx lifetime is not higher-ranked, so the closure is required"
    )]
    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        match self.direction {
            FlexDirection::Vertical => self.fold_main_axis_intrinsics(ctx, width, |ctx, i, e| {
                ctx.child_min_intrinsic_height(i, e)
            }),
            FlexDirection::Horizontal => self.fold_cross_axis_intrinsics(
                ctx,
                width,
                |ctx, i, e| ctx.child_max_intrinsic_width(i, e),
                |ctx, i, e| ctx.child_min_intrinsic_height(i, e),
            ),
        }
    }

    // Closure is load-bearing: a `BoxIntrinsicsContext::child_*` method path is rejected
    // ("implementation of `FnMut` is not general enough" -- the fn item's ctx lifetime
    // is not higher-ranked), so the closure cannot be replaced by a method reference.
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "a `child_*` method path is rejected as `FnMut` not general enough because the fn item's ctx lifetime is not higher-ranked, so the closure is required"
    )]
    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        match self.direction {
            FlexDirection::Vertical => self.fold_main_axis_intrinsics(ctx, width, |ctx, i, e| {
                ctx.child_max_intrinsic_height(i, e)
            }),
            FlexDirection::Horizontal => self.fold_cross_axis_intrinsics(
                ctx,
                width,
                |ctx, i, e| ctx.child_max_intrinsic_width(i, e),
                |ctx, i, e| ctx.child_max_intrinsic_height(i, e),
            ),
        }
    }

    // paint() uses default no-op - Flex just positions children

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, FlexParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }

        // Spacing that is not negative (and not NaN) leaves each child after
        // the one before it along the main axis, the order the search reads
        // (ADR-0440); the space alignment adds between them is never negative,
        // since `compute_child_offsets` clamps the free space. Negative spacing
        // pulls children over each other, and they are tested from the last.
        if self.spacing >= 0.0 {
            let axis = match self.direction {
                FlexDirection::Horizontal => Axis::Horizontal,
                FlexDirection::Vertical => Axis::Vertical,
            };
            return ctx.hit_test_children_in_sequence(axis);
        }
        (0..self.child_count)
            .rev()
            .any(|index| ctx.hit_test_child_at_layout_offset(index))
    }
}

/// `spacing` when it is finite, else zero: a NaN or infinite spacing would
/// leave every child after the first at a NaN offset.
fn finite_spacing(spacing: f64) -> f64 {
    if spacing.is_finite() { spacing } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_rendering::RenderUpdateImpact;

    /// Reconfigures `flex` with its own settings and `spacing`.
    fn respace(flex: &mut RenderFlex, spacing: f64) -> RenderUpdateImpact {
        flex.update_layout_configuration(
            flex.main_axis_alignment,
            flex.main_axis_size,
            flex.cross_axis_alignment,
            spacing,
        )
    }

    #[test]
    fn a_non_finite_spacing_is_kept_as_zero() {
        for spacing in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                RenderFlex::row().with_spacing(spacing).spacing,
                0.0,
                "{spacing}"
            );
            let mut flex = RenderFlex::row().with_spacing(4.0);
            assert_eq!(respace(&mut flex, spacing), RenderUpdateImpact::LAYOUT);
            assert_eq!(flex.spacing, 0.0, "{spacing} after 4");
            assert_eq!(
                respace(&mut flex, spacing),
                RenderUpdateImpact::NONE,
                "{spacing} again"
            );
        }
        assert_eq!(RenderFlex::row().with_spacing(-3.0).spacing, -3.0);
    }

    #[test]
    fn a_change_to_any_one_setting_asks_for_layout() {
        let mut flex = RenderFlex::row();
        assert_eq!(respace(&mut flex, 10.0), RenderUpdateImpact::LAYOUT);
        assert_eq!(flex.spacing, 10.0);
        assert_eq!(respace(&mut flex, 10.0), RenderUpdateImpact::NONE);
        let cross = flex.cross_axis_alignment;
        let size = flex.main_axis_size;
        assert_eq!(
            flex.update_layout_configuration(MainAxisAlignment::End, size, cross, 10.0),
            RenderUpdateImpact::LAYOUT
        );
        assert_eq!(
            flex.update_layout_configuration(
                MainAxisAlignment::End,
                MainAxisSize::Min,
                cross,
                10.0
            ),
            RenderUpdateImpact::LAYOUT
        );
        assert_eq!(
            flex.update_layout_configuration(
                MainAxisAlignment::End,
                MainAxisSize::Min,
                CrossAxisAlignment::End,
                10.0
            ),
            RenderUpdateImpact::LAYOUT
        );
    }
}
