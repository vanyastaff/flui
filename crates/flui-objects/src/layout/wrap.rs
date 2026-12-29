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
//!
//! # A wrap that stops
//!
//! With `max_runs` the wrap lays out at most that many runs, and the children
//! after the last are hidden: laid out, and neither painted, hit nor visited
//! for semantics. With an indicator the last child is the overflow
//! indicator, which takes no part in the runs. When children are left over
//! the last run is split again by the leading-run rule (`leading_run`, the
//! rule of `RenderToolbarItems`' collapsed row) with room held for the
//! indicator, which is placed at the end of that run; when nothing is left
//! over the indicator is hidden. Without `max_runs` nothing is left over.
//!
//! The room held for the indicator is a reserve kept with the key it was
//! taken under: the constraints, the direction, the spacing, `max_runs`, the
//! number of children and the main-axis extents of the children the runs
//! read, in order, up to the first one past the runs kept. The indicator's
//! own extent is not in the key, and a layout whose runs leave nothing out
//! keeps no reserve. While the key holds, the reserve is the wider of the
//! indicator now and the reserve kept. A wrap told the hidden count its
//! indicator was built with (`set_indicator_count`) keeps instead the extent
//! last measured for each count and holds the widest of the indicator now and
//! the other counts' extents, so a replaced indicator gives up the old one's
//! room as each count is measured again; zero, the count before the first
//! layout, keeps no extent. Either way an indicator whose extent depends only
//! on its count widens the reserve from the first relabel on: the hidden count
//! steps back at most once, then only grows, and the relabelling ends within
//! as many rebuilds as there are children. An indicator that resizes at one count (an animated label) moves
//! only that count's extent, and the extent a count held when the split moved
//! past it keeps the split there, so the split settles once the indicator
//! does. A key that changes starts the reserve again from the indicator's
//! extent.
//!
//! # The split and its wake
//!
//! What a layout shows (the leading children and the indicator) is one
//! answer, cleared when a layout starts and written when the walk accepts the
//! size it returns, which paint, hit testing and the semantics visit read.
//! The overflow answer, the split (how many children are shown and hidden)
//! and the reserve are measures: a layout writes them only when none of the
//! measures its runs read is a stand-in (`descendant_layout_degraded`, read
//! after each child). Otherwise it keeps the last measured split and reserve
//! and leaves the overflow answer as the layout began it, clipping. The runs
//! read the children up to the first one past the last run kept and the
//! indicator, which is laid out right after that child, so a stand-in among
//! the hidden children after it holds back nothing. A measured layout writes
//! the split to its [`WrapSplit`], whose wake the widget installs, before it
//! writes what it shows, the overflow answer and the reserve; the record runs
//! the wake when the split changed, so a wake that panics leaves the wrap
//! showing nothing and clipping, with the last measured reserve. A
//! dry layout and a dry baseline take the same reserve from the one kept, so
//! they make the layout's choice, except in a pass where a child of the
//! layout reads a stand-in, which no dry query sees.

use std::num::NonZeroUsize;

use crate::VerticalDirection;
use crate::shown::OverflowClip;
use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::Axis;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::paint::Clip;
use smallvec::SmallVec;

use flui_rendering::{
    BoxProtocol, Protocol,
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext, PaintContext,
    },
    parent_data::BoxParentData,
    traits::{ContentFit, RenderBox, TextBaseline},
};

use super::gap::gap;
use super::leading_run::leading_run;
use super::wrap_split::WrapSplit;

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
    /// Number of consecutive children in this run from the first, the
    /// indicator not counted.
    child_count: usize,
    /// The indicator's index when the run ends with it.
    indicator: Option<usize>,
    /// Total main-axis extent of this run: sum of child main extents plus the
    /// spacing gaps between them.
    main_axis_extent: f64,
    /// Maximum cross-axis extent among all children in this run.
    cross_axis_extent: f64,
}

impl RunMetrics {
    /// How many children the run places, the indicator included.
    fn placed(&self) -> usize {
        self.child_count + usize::from(self.indicator.is_some())
    }

    /// The index of the child at `position` in the run, in child order.
    fn index_at(&self, position: usize) -> usize {
        match self.indicator {
            Some(indicator) if position == self.child_count => indicator,
            _ => self.first_child_index + position,
        }
    }
}

/// What a layout shows of its children: the first `leading`, and the
/// indicator at its index when it is shown. Paint, hit testing and the
/// semantics visit read it and nothing else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Shown {
    leading: usize,
    indicator: Option<usize>,
}

impl Shown {
    fn contains(self, slot: usize) -> bool {
        slot < self.leading || self.indicator == Some(slot)
    }
}

/// The room a wrap holds for its indicator and the key it was taken under.
#[derive(Debug, Clone, PartialEq)]
struct IndicatorReserve {
    constraints: BoxConstraints,
    direction: Axis,
    spacing: f64,
    max_runs: NonZeroUsize,
    /// How many children come before the indicator.
    children: usize,
    /// The main-axis extents of the children the runs read, in order: up to
    /// and including the first one past the runs kept.
    extents: Vec<f64>,
    /// The indicator's main-axis extent last measured for each hidden count
    /// it was built with under this key, one entry per count from one to
    /// `children`, so at most `children` entries.
    labels: Vec<(usize, f64)>,
    /// The room the last measured layout held.
    extent: f64,
}

/// Intermediate result of the wrap sizing pass (Phases 1-2), shared between
/// `perform_layout` (which continues to Phase 3 positioning) and
/// `compute_dry_layout` (which only needs the container size).
struct WrapSizes {
    /// Constrained container size.
    container: Size,
    /// Run descriptors built in Phase 1; used by Phase 3 for positioning.
    runs: SmallVec<[RunMetrics; 8]>,
    /// Per-child sizes in child order, parallel to the child index; used by
    /// Phase 3 to compute each child's main/cross extent and offset.
    child_sizes: SmallVec<[Size; 16]>,
    /// The children the runs place.
    shown: Shown,
    /// The children before the indicator that the runs do not place.
    hidden: usize,
    /// The room held for the indicator, when the wrap has one and `max_runs`
    /// leaves children out.
    reserve: Option<f64>,
    /// The first child past the runs kept, when `max_runs` leaves children
    /// out.
    past_runs: Option<usize>,
    /// How many of the first measures, in the order `compute_runs` takes
    /// them, the runs read: the children up to `past_runs` and the indicator
    /// after it, or every child before the indicator when the runs keep them
    /// all.
    read_by_runs: usize,
}

/// Cross-axis interval and contiguous leading-child range of one laid-out run,
/// stored in ascending `cross_start` order for binary-search hit testing (ADR-0440).
#[derive(Debug, Clone, Copy)]
struct HitRun {
    cross_start: f64,
    cross_extent: f64,
    first_child: usize,
    child_count: usize,
}

/// What a layout decided beyond its geometry, committed with its size.
struct Decided {
    shown: Shown,
    hidden: usize,
    reserve: Option<IndicatorReserve>,
    /// Runs positioned by the last layout when `spacing >= 0.0` and
    /// `run_spacing >= 0.0`, in ascending cross-axis order.
    hit_runs: SmallVec<[HitRun; 8]>,
    /// Whether no measure the runs read was a stand-in, so that the overflow
    /// answer, the split and the reserve, which read no other measure, are
    /// true of the children.
    measured: bool,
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
    /// The most runs the wrap lays out; the children after the last are
    /// hidden. `None` by default: as many runs as the children take.
    max_runs: Option<NonZeroUsize>,
    /// Whether the last child is the overflow indicator, placed at the end
    /// of the last run while children are left over and hidden otherwise.
    indicator: bool,
    /// The hidden count the indicator was built with. A wrap that knows it
    /// keeps the indicator's extent last measured for each count, so that a
    /// replaced indicator gives up the room of the old one; `None` takes
    /// every indicator extent as one for a new count, which can only widen
    /// the room.
    indicator_count: Option<usize>,
    /// What the last committed layout shows; nothing before the first and
    /// after a layout that failed or whose size the walk refused.
    shown: Shown,
    /// Cross-axis run intervals from the last committed layout when `spacing`
    /// and `run_spacing` are non-negative, used by `hit_test` (ADR-0440).
    hit_runs: SmallVec<[HitRun; 8]>,
    /// The room held for the indicator and its key, as the last measured
    /// layout left them.
    reserve: Option<IndicatorReserve>,
    /// The record each measured layout writes its split to.
    split: WrapSplit,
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
            max_runs: None,
            indicator: false,
            indicator_count: None,
            shown: Shown::default(),
            hit_runs: SmallVec::new(),
            reserve: None,
            split: WrapSplit::new(),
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

    /// Updates widget-owned layout configuration while preserving what layout
    /// committed. A negative or non-finite spacing or run spacing is taken as
    /// 0.
    pub fn update_configuration(
        &mut self,
        direction: Axis,
        alignment: WrapAlignment,
        spacing: f64,
        run_alignment: WrapAlignment,
        run_spacing: f64,
        cross_axis_alignment: WrapCrossAlignment,
    ) -> flui_rendering::RenderUpdateImpact {
        let spacing = gap(spacing);
        let run_spacing = gap(run_spacing);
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

    /// Builder: sets the minimum gap between children within a run. A
    /// negative or non-finite gap is taken as 0.
    #[must_use]
    pub fn with_spacing(mut self, spacing: f64) -> Self {
        self.spacing = gap(spacing);
        self
    }

    /// Builder: sets alignment of runs along the cross axis.
    #[must_use]
    pub fn with_run_alignment(mut self, run_alignment: WrapAlignment) -> Self {
        self.run_alignment = run_alignment;
        self
    }

    /// Builder: sets the minimum gap between adjacent runs. A negative or
    /// non-finite gap is taken as 0.
    #[must_use]
    pub fn with_run_spacing(mut self, run_spacing: f64) -> Self {
        self.run_spacing = gap(run_spacing);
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

    /// Builder: lays out at most `max_runs` runs and hides the children
    /// after the last; `None` lays out every child.
    #[must_use]
    pub fn with_max_runs(mut self, max_runs: Option<NonZeroUsize>) -> Self {
        self.max_runs = max_runs;
        self
    }

    /// Sets the most runs the wrap lays out; a change lays it out again.
    pub fn set_max_runs(
        &mut self,
        max_runs: Option<NonZeroUsize>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.max_runs == max_runs {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.max_runs = max_runs;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Builder: whether the last child is the overflow indicator, shown at
    /// the end of the last run while children are left over.
    #[must_use]
    pub fn with_indicator(mut self, indicator: bool) -> Self {
        self.indicator = indicator;
        self
    }

    /// Builder: the hidden count the indicator was built with (see
    /// [`Self::set_indicator_count`]).
    #[must_use]
    pub fn with_indicator_count(mut self, count: usize) -> Self {
        self.indicator_count = Some(count);
        self
    }

    /// Sets the hidden count the indicator was built with. The wrap keeps the
    /// indicator's extent last measured for each count from one to the
    /// number of children before the indicator; zero, the count before the
    /// first layout, and a larger count keep none. The room held is the
    /// widest of the indicator now and the extents of the other counts, so a
    /// layout and the next one under the same inputs hold the same room: a
    /// relabel to a new count can only widen it, and a replaced indicator
    /// gives up the old one's room as each count is measured again. A new
    /// count lays the wrap out again, so the extent of an indicator whose
    /// size the relabel kept is measured for the count too.
    pub fn set_indicator_count(&mut self, count: usize) -> flui_rendering::RenderUpdateImpact {
        if self.indicator_count.replace(count) == Some(count) {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            flui_rendering::RenderUpdateImpact::LAYOUT
        }
    }

    /// Builder: the record each measured layout writes its split to. A wrap
    /// built without one writes to a record of its own.
    #[must_use]
    pub fn with_split(mut self, split: WrapSplit) -> Self {
        self.split = split;
        self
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

    /// The indicator's index among `child_count` children: the last child,
    /// when the wrap has an indicator and a child.
    fn indicator_index(&self, child_count: usize) -> Option<usize> {
        (self.indicator && child_count > 0).then(|| child_count - 1)
    }

    /// The main extent of a run of extent `main` grown by a child of extent
    /// `next` and the spacing before it, or `None` when that passes
    /// `main_limit` by more than [`PRECISION_TOLERANCE`] and the child starts
    /// a new run.
    fn grown(&self, main: f64, next: f64, main_limit: f64) -> Option<f64> {
        let grown = main + next + self.spacing;
        (grown - main_limit <= PRECISION_TOLERANCE).then_some(grown)
    }

    /// The runs of children whose `(main, cross)` extents are `extents`,
    /// under `main_limit`, with what they show and how many children before
    /// the indicator they leave out.
    ///
    /// The children before the indicator form runs, a new one starting when
    /// the current run's main extent plus the next child's plus `spacing`
    /// passes `main_limit` by more than [`PRECISION_TOLERANCE`]. Past
    /// `max_runs` the runs are dropped; with an indicator the last run kept
    /// is split again by the leading-run rule with `reserve` held for the
    /// indicator, which ends that run. `reserve` is read only then. The rule
    /// reads the children of that run and the first child past it, the ones
    /// `compute_runs` measures before the indicator.
    fn arrange_runs(
        &self,
        extents: &[(f64, f64)],
        main_limit: f64,
        reserve: Option<f64>,
    ) -> (SmallVec<[RunMetrics; 8]>, Shown, usize) {
        let indicator = self.indicator_index(extents.len());
        let items = indicator.unwrap_or(extents.len());
        let mut runs: SmallVec<[RunMetrics; 8]> = SmallVec::new();
        let mut first = 0_usize;
        while first < items {
            let mut count = 1_usize;
            let mut main = extents[first].0;
            while first + count < items {
                let Some(grown) = self.grown(main, extents[first + count].0, main_limit) else {
                    break;
                };
                main = grown;
                count += 1;
            }
            runs.push(self.run_of(extents, first, count, None));
            first += count;
        }

        let mut shown = Shown {
            leading: items,
            indicator: None,
        };
        if let Some(max_runs) = self.max_runs
            && runs.len() > max_runs.get()
        {
            let past_runs = runs[max_runs.get()].first_child_index;
            runs.truncate(max_runs.get());
            let last = runs.last_mut().expect("BUG: max_runs is at least one");
            if let (Some(index), Some(reserve)) = (indicator, reserve) {
                let competing = extents[last.first_child_index..=past_runs]
                    .iter()
                    .map(|&(main, _)| main)
                    .collect::<Vec<f64>>();
                let kept = leading_run(&competing, self.spacing, main_limit, reserve);
                *last = self.run_of(extents, last.first_child_index, kept, Some(index));
            }
            shown = Shown {
                leading: last.first_child_index + last.child_count,
                indicator: last.indicator,
            };
        }
        (runs, shown, items - shown.leading)
    }

    /// The metrics of a run of the `count` children from `first`, ended by
    /// the child at `indicator` when one is given.
    fn run_of(
        &self,
        extents: &[(f64, f64)],
        first: usize,
        count: usize,
        indicator: Option<usize>,
    ) -> RunMetrics {
        let mut main = 0.0_f64;
        let mut cross = 0.0_f64;
        let placed = (first..first + count).chain(indicator);
        for (position, index) in placed.enumerate() {
            let (child_main, child_cross) = extents[index];
            main = if position == 0 {
                child_main
            } else {
                main + child_main + self.spacing
            };
            cross = cross.max(child_cross);
        }
        RunMetrics {
            first_child_index: first,
            child_count: count,
            indicator,
            main_axis_extent: main,
            cross_axis_extent: cross,
        }
    }

    /// The reserve the last measured layout left, while its key holds for
    /// children of `extents` laid out under `constraints` whose runs leave
    /// out the children from `past_runs` on.
    fn kept_reserve(
        &self,
        constraints: &BoxConstraints,
        extents: &[(f64, f64)],
        past_runs: usize,
        max_runs: NonZeroUsize,
    ) -> Option<&IndicatorReserve> {
        self.reserve.as_ref().filter(|reserve| {
            reserve.constraints == *constraints
                && reserve.direction == self.direction
                && reserve.spacing == self.spacing
                && reserve.max_runs == max_runs
                && reserve.children + 1 == extents.len()
                && reserve
                    .extents
                    .iter()
                    .copied()
                    .eq(extents[..=past_runs].iter().map(|&(main, _)| main))
        })
    }

    /// The room to hold for the indicator among children of `extents` laid
    /// out under `constraints`, when the wrap has an indicator and its runs
    /// leave out the children from `past_runs` on. With no reserve kept
    /// ([`Self::kept_reserve`]) it is the indicator's main extent. With one,
    /// it is the wider of the indicator's extent and the room kept, or, for
    /// a wrap told the count its indicator was built with, the widest of the
    /// indicator's extent and the extents kept for the other counts.
    fn reserve_for(
        &self,
        constraints: &BoxConstraints,
        extents: &[(f64, f64)],
        past_runs: Option<usize>,
    ) -> Option<f64> {
        let index = self.indicator_index(extents.len())?;
        let max_runs = self.max_runs?;
        let indicator = extents[index].0;
        let Some(kept) = self.kept_reserve(constraints, extents, past_runs?, max_runs) else {
            return Some(indicator);
        };
        Some(match self.indicator_count {
            Some(count) => kept
                .labels
                .iter()
                .filter(|&&(labelled, _)| labelled != count)
                .fold(indicator, |room, &(_, extent)| room.max(extent)),
            None => kept.extent.max(indicator),
        })
    }

    /// The reserve `sized` held, with its key, to keep when the layout
    /// under `constraints` commits as a measure: none when the runs leave
    /// nothing out.
    fn reserve_record(
        &self,
        constraints: BoxConstraints,
        sized: &WrapSizes,
    ) -> Option<IndicatorReserve> {
        let extent = sized.reserve?;
        let past_runs = sized.past_runs?;
        let max_runs = self.max_runs?;
        let index = self.indicator_index(sized.child_sizes.len())?;
        let extents: SmallVec<[(f64, f64); 16]> = sized
            .child_sizes
            .iter()
            .map(|&size| (self.main_extent(size), self.cross_extent(size)))
            .collect();
        let mut labels = self
            .kept_reserve(&constraints, &extents, past_runs, max_runs)
            .map_or_else(Vec::new, |reserve| reserve.labels.clone());
        if let Some(count) = self
            .indicator_count
            .filter(|count| (1..=index).contains(count))
        {
            labels.retain(|&(labelled, _)| labelled != count);
            labels.push((count, extents[index].0));
        }
        Some(IndicatorReserve {
            constraints,
            direction: self.direction,
            spacing: self.spacing,
            max_runs,
            children: index,
            extents: extents[..=past_runs]
                .iter()
                .map(|&(main, _)| main)
                .collect::<Vec<f64>>(),
            labels,
            extent,
        })
    }

    /// Phases 1-2 of wrap layout, shared between `perform_layout`,
    /// `compute_dry_layout` and `compute_dry_baseline`.
    ///
    /// **Phase 1, run building**: lays each child out through `measure`
    /// under the main-axis maximum and builds the runs ([`Self::arrange_runs`]),
    /// holding the room [`Self::reserve_for`] gives for the indicator.
    ///
    /// **Phase 2, container sizing**: constrains the union of the runs
    /// kept against `constraints` to produce the final [`Size`].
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
                runs: SmallVec::new(),
                child_sizes: SmallVec::new(),
                shown: Shown::default(),
                hidden: 0,
                reserve: None,
                past_runs: None,
                read_by_runs: 0,
            });
        }

        let child_constraints = self.child_constraints(&constraints);
        let main_limit = self.main_limit(&constraints);

        // Phase 1: lay the children out. The children before the indicator
        // go in order, and the indicator right after the first child past
        // the runs kept, or after them all, so that the measures the runs
        // read come first and a stand-in among the ones after them, the
        // hidden children's, holds back no answer (`read_by_runs`).
        let indicator = self.indicator_index(child_count);
        let items = indicator.unwrap_or(child_count);
        let mut child_sizes: SmallVec<[Size; 16]> = SmallVec::with_capacity(child_count);
        child_sizes.resize(child_count, Size::ZERO);
        let mut past_runs = None;
        let mut run_count = 0_usize;
        let mut run_main = 0.0_f64;
        for i in 0..items {
            let size = measure(i, child_constraints)?;
            child_sizes[i] = size;
            let main = self.main_extent(size);
            if let Some(grown) = self
                .grown(run_main, main, main_limit)
                .filter(|_| run_count > 0)
            {
                run_main = grown;
            } else {
                run_count += 1;
                run_main = main;
            }
            if past_runs.is_none() && self.max_runs.is_some_and(|max| run_count > max.get()) {
                past_runs = Some(i);
                if let Some(index) = indicator {
                    child_sizes[index] = measure(index, child_constraints)?;
                }
            }
        }
        let read_by_runs = if let Some(past) = past_runs {
            past + 1 + usize::from(indicator.is_some())
        } else {
            if let Some(index) = indicator {
                child_sizes[index] = measure(index, child_constraints)?;
            }
            items
        };
        let extents: SmallVec<[(f64, f64); 16]> = child_sizes
            .iter()
            .map(|&size| (self.main_extent(size), self.cross_extent(size)))
            .collect();
        let reserve = self.reserve_for(&constraints, &extents, past_runs);
        let (runs, shown, hidden) = self.arrange_runs(&extents, main_limit, reserve);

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
            shown,
            hidden,
            reserve,
            past_runs,
            read_by_runs,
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
            let placed = run.placed();
            let (mut main_cursor, child_gap) = distribute_space(
                self.alignment,
                (container_main - run.main_axis_extent).max(0.0),
                self.spacing,
                placed,
                flip_main,
            );
            for position_in_run in 0..placed {
                let index = run.index_at(if flip_main {
                    placed - 1 - position_in_run
                } else {
                    position_in_run
                });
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

    /// Simulate the run-building of [`Self::arrange_runs`] at `max_main`,
    /// using as a proxy size each child's max-intrinsic main extent, bounded
    /// by `max_main` as [`Self::child_constraints`] bounds the child, and
    /// return the total cross-axis extent of the runs kept. The indicator's
    /// room is its own max-intrinsic main extent: an intrinsic query has no
    /// constraints to key a kept reserve by.
    ///
    /// This is an approximation (a dry layout would be exact), but it
    /// gives reasonable intrinsic values.
    fn simulate_wrap_cross(
        &self,
        max_main: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let child_count = ctx.child_count();
        let mut extents = Vec::with_capacity(child_count);
        for i in 0..child_count {
            extents.push(match self.direction {
                Axis::Horizontal => {
                    let w = ctx
                        .child_max_intrinsic_width(i, f64::INFINITY)?
                        .min(max_main);
                    let h = ctx.child_min_intrinsic_height(i, w)?;
                    (w, h)
                }
                Axis::Vertical => {
                    let h = ctx
                        .child_max_intrinsic_height(i, f64::INFINITY)?
                        .min(max_main);
                    let w = ctx.child_min_intrinsic_width(i, h)?;
                    (h, w)
                }
            });
        }
        let reserve = self
            .indicator_index(child_count)
            .map(|index| extents[index].0);
        let (runs, _, _) = self.arrange_runs(&extents, max_main, reserve);
        Ok(runs.iter().map(|run| run.cross_axis_extent).sum::<f64>()
            + self.run_spacing * runs.len().saturating_sub(1) as f64)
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
        out.field("max_runs", &self.max_runs.map(NonZeroUsize::get))
            .default(&None::<usize>);
        out.field("indicator", &self.indicator).default(&false);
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
    /// child with its `cross_axis_alignment` offset within the run. Only the
    /// children the runs place are positioned; a hidden child keeps the
    /// offset it had.
    fn lay_out(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<(Size, bool, Decided)> {
        let constraints = *ctx.constraints();
        let child_count = ctx.child_count();

        // The walk reports a stand-in for the pass so far, so the report is
        // read after each measure: the runs read no stand-in when the first
        // measure that finds one comes after those they read.
        let mut measures = 0_usize;
        let mut first_stand_in: Option<usize> = None;
        let sized = self.compute_runs(constraints, child_count, |i, c| {
            let size = ctx.layout_child(i, c)?;
            if first_stand_in.is_none() && ctx.descendant_layout_degraded() {
                first_stand_in = Some(measures);
            }
            measures += 1;
            Ok(size)
        })?;
        let hit_runs = if self.spacing >= 0.0 && self.run_spacing >= 0.0 {
            self.collect_hit_runs(&sized)
        } else {
            SmallVec::new()
        };
        let decided = Decided {
            shown: sized.shown,
            hidden: sized.hidden,
            reserve: self.reserve_record(constraints, &sized),
            hit_runs,
            measured: first_stand_in.is_none_or(|first| first >= sized.read_by_runs),
        };

        // Zero-child fast path: compute_runs already returns
        // constraints.smallest(), and nothing can overflow a wrap with no
        // children.
        if child_count == 0 {
            self.reported_baselines = [None; 2];
            return Ok((sized.container, false, decided));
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
        // constraints), a run breaks before it passes that maximum by more
        // than the tolerance (`arrange_runs`), and the last run that ends with
        // the indicator holds only the children `leading_run` leaves room for
        // beside a reserve at least the indicator's extent, so the main
        // operand stands for the rule, not for a layout a test can build.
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

        Ok((container, overflows, decided))
    }

    /// Commits a layout that returned `size`. The split, written when the
    /// walk accepts `size` and the runs read no stand-in, goes first: its wake
    /// is user code, and a wake that panics fails the pass with the split
    /// record holding the new split, its change still owed, and with the
    /// overflow answer, what the wrap shows and the reserve as
    /// `perform_layout` began them. Then the overflow answer, read from no
    /// stand-in ([`OverflowClip::commit_shown`]); what the layout shows, once
    /// the walk accepts `size`; and the reserve, when the runs also read no
    /// stand-in.
    fn commit_pass(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
        size: Size,
        overflows: bool,
        decided: Decided,
    ) -> flui_rendering::RenderResult<Size> {
        let accepted = <BoxProtocol as Protocol>::validate_layout_output(
            "RenderWrap",
            ctx.constraints(),
            &size,
        )
        .is_ok();
        if accepted && decided.measured {
            self.split.commit(decided.shown.leading, decided.hidden);
        }
        let size = self
            .overflow
            .commit_shown(ctx, Ok((size, decided.measured.then_some(overflows))))?;
        if accepted {
            self.shown = decided.shown;
            self.hit_runs = decided.hit_runs;
            if decided.measured && self.reserve != decided.reserve {
                self.reserve = decided.reserve;
                ctx.invalidate_dry_cache();
            }
        }
        Ok(size)
    }
}

// ── RenderBox impl ────────────────────────────────────────────────────────────

impl RenderBox for RenderWrap {
    type Arity = Variable;
    type ParentData = BoxParentData;
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn inspect_layout(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("has_visual_overflow", &self.overflow.clips());
        out.field("shown", &self.shown.leading);
        if self.indicator {
            out.field("indicator_shown", &self.shown.indicator.is_some());
        }
        if let Some(reserve) = &self.reserve {
            out.field("reserve", &reserve.extent)
                .unit(flui_foundation::inspect::Unit::LogicalPx);
        }
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        self.overflow.begin();
        self.shown = Shown::default();
        self.hit_runs.clear();
        // An error, or a panic in a child's layout or in the split's wake,
        // leaves the overflow answer and what the wrap shows as `begin` and
        // the line above wrote them.
        let (size, overflows, decided) = self.lay_out(ctx)?;
        self.commit_pass(ctx, size, overflows, decided)
    }

    fn content_fit(&self, _size: Size) -> ContentFit {
        ContentFit::HoldsChildren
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
            Axis::Horizontal => self.widest_child(ctx, |ctx, i| {
                ctx.child_min_intrinsic_width(i, f64::INFINITY)
            }),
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
            Axis::Horizontal => self.one_run_extent(ctx, |ctx, i| {
                ctx.child_max_intrinsic_width(i, f64::INFINITY)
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
            Axis::Vertical => self.widest_child(ctx, |ctx, i| {
                ctx.child_min_intrinsic_height(i, f64::INFINITY)
            }),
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
            Axis::Vertical => self.one_run_extent(ctx, |ctx, i| {
                ctx.child_max_intrinsic_height(i, f64::INFINITY)
            }),
        }
    }

    // ── Paint, hit testing and semantics ──────────────────────────────────────

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        // A `Wrap` clips only when it
        // actually overflowed AND a behaviour was asked for — the default is
        // `Clip::None`, so the common case pushes no layer at all. That is the
        // opposite default from a viewport, and deliberately so: a viewport
        // exists to show a window onto larger content, while a wrap overflows
        // only when its constraints could not hold what it was given.
        let shown = self.shown;
        let paint_shown = |ctx: &mut PaintContext<'_, Variable>| {
            for i in 0..shown.leading {
                ctx.paint_child(i);
            }
            if let Some(indicator) = shown.indicator {
                ctx.paint_child(indicator);
            }
        };
        if let Some(clip_rect) = self.overflow.clip(self.clip_behavior, ctx.size()) {
            ctx.with_clip_rect(clip_rect, self.clip_behavior, paint_shown);
        } else {
            paint_shown(ctx);
        }
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        self.overflow.clip(self.clip_behavior, size)
    }

    /// Only the children the last committed layout shows are in the
    /// semantics tree.
    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.shown.contains(child_slot)
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }

        // Reverse paint order: the indicator is painted last, on top.
        let shown = self.shown;
        if let Some(indicator) = shown.indicator
            && ctx.hit_test_child_at_layout_offset(indicator)
        {
            return true;
        }
        if shown.leading == 0 {
            return false;
        }
        if !self.hit_runs.is_empty()
            && let Some(hit) = self.hit_test_runs_in_sequence(ctx)
        {
            return hit;
        }
        (0..shown.leading)
            .rev()
            .any(|i| ctx.hit_test_child_at_layout_offset(i))
    }
}

impl RenderWrap {
    /// Collects the cross-axis interval and leading-child range of each run in
    /// ascending cross-axis order, matching [`Self::visit_offsets`].
    fn collect_hit_runs(&self, sized: &WrapSizes) -> SmallVec<[HitRun; 8]> {
        let runs = &sized.runs;
        let mut hit_runs = SmallVec::with_capacity(runs.len());
        if runs.is_empty() {
            return hit_runs;
        }
        let container_cross = self.cross_extent(sized.container);
        let (_, flip_cross) = self.axes_flipped();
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
        for run_position in 0..num_runs {
            let run = &runs[if flip_cross {
                num_runs - 1 - run_position
            } else {
                run_position
            }];
            hit_runs.push(HitRun {
                cross_start: cross_cursor,
                cross_extent: run.cross_axis_extent,
                first_child: run.first_child_index,
                child_count: run.child_count,
            });
            cross_cursor += run.cross_axis_extent + run_gap;
        }
        hit_runs
    }

    /// Binary-searches `self.hit_runs` along the cross axis and searches each
    /// candidate run's leading children along `self.direction` when the walk
    /// lent laid-out child rects (ADR-0440). Returns `None` when rects are not
    /// lent or a child has no rect, telling `hit_test` to fall back to scanning.
    fn hit_test_runs_in_sequence(
        &self,
        ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>,
    ) -> Option<bool> {
        let cross = match self.direction {
            Axis::Horizontal => ctx.position().dy,
            Axis::Vertical => ctx.position().dx,
        };
        let first_after = self
            .hit_runs
            .partition_point(|run| run.cross_start <= cross);
        if first_after == 0 {
            return ctx.try_hit_test_children_in_sequence(0..0, self.direction);
        }
        let (_, flip_cross) = self.axes_flipped();
        let mut candidates: SmallVec<[usize; 4]> = SmallVec::new();
        let mut rank = first_after;
        let mut non_empty = 0;
        while rank > 0 && non_empty < 2 {
            rank -= 1;
            let run = self.hit_runs[rank];
            if run.cross_extent > 0.0 {
                non_empty += 1;
            }
            if run.child_count > 0 {
                candidates.push(rank);
            }
        }
        if candidates.is_empty() {
            return ctx.try_hit_test_children_in_sequence(0..0, self.direction);
        }
        if flip_cross {
            candidates.reverse();
        }
        for rank in candidates {
            let run = self.hit_runs[rank];
            if ctx.try_hit_test_children_in_sequence(
                run.first_child..run.first_child + run.child_count,
                self.direction,
            )? {
                return Some(true);
            }
        }
        Some(false)
    }
}

impl RenderWrap {
    /// The main extent that admits in one run every child before the
    /// indicator, each `extent_of` long, with the spacing between them: the
    /// indicator is hidden when everything fits.
    fn one_run_extent(
        &self,
        ctx: &mut BoxIntrinsicsContext<'_>,
        mut extent_of: impl FnMut(
            &mut BoxIntrinsicsContext<'_>,
            usize,
        ) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<f64> {
        let child_count = ctx.child_count();
        let items = self.indicator_index(child_count).unwrap_or(child_count);
        (0..items).try_fold(0.0, |extent, i| {
            let child = extent_of(ctx, i)?;
            Ok(extent + if i == 0 { 0.0 } else { self.spacing } + child)
        })
    }

    /// The largest main extent, by `extent_of`, among the children before the
    /// indicator. The indicator is left out as in [`Self::one_run_extent`],
    /// so the minimum is never above the maximum: a run that keeps no child
    /// lays the indicator out within the main-axis limit, whatever it is.
    fn widest_child(
        &self,
        ctx: &mut BoxIntrinsicsContext<'_>,
        mut extent_of: impl FnMut(
            &mut BoxIntrinsicsContext<'_>,
            usize,
        ) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<f64> {
        let child_count = ctx.child_count();
        let items = self.indicator_index(child_count).unwrap_or(child_count);
        (0..items).try_fold(0.0_f64, |widest, i| Ok(widest.max(extent_of(ctx, i)?)))
    }
}

// ── Unit tests ────────────────────────────────────────────────────────────────
