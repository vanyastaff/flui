//! `RenderGrid`: lays its children out on a grid of column and row tracks, each sized by a
//! [`TrackSize`] through the `tracks` module that also sizes `RenderTable`'s columns.
//!
//! - **Placement.** A child whose [`GridParentData`] names a column or a row is placed first,
//!   at that cell (a coordinate it leaves unnamed is 0); two such children whose areas overlap
//!   are a layout error, since layering is a `Stack`'s job inside a cell. The other children
//!   take, in child order, the first free run of cells at or after the previous one's, in row
//!   order. No child is moved back to fill a hole, so the visual order never departs from the
//!   child order, which is the reading, focus and paint order. A cell named past the declared
//!   tracks adds implicit tracks of the grid's implicit size. A row the cursor scans from column
//!   0 and finds blocked at every column is blocked until the lowest end of what blocked it, so
//!   the cursor jumps there rather than probing each row before it.
//! - **Sizing.** Columns first: a content track takes the widest intrinsic width of the
//!   children that span it alone; then each child that spans several tracks, the narrowest spans
//!   first, shares its excess over its tracks and the gaps between them equally among the
//!   spanned tracks that can grow (content or flex), and a content track keeps its share. A flex
//!   track has no content floor, so it keeps no share and grows only with the free room; a
//!   fixed or fraction track keeps its size. `tracks::resolve` then distributes the room. Rows
//!   second, the same way, each child asked for its intrinsic height at the width of the
//!   columns it spans. A child's intrinsic extent that is not finite counts as zero: one child
//!   asking for unbounded room does not stretch its tracks. A `Fraction` track is a share of the
//!   axis's maximum less its gaps, so fractions that sum to one fill it with the gaps.
//! - **An unbounded axis.** A track with a flex factor on an axis whose maximum is unbounded is a
//!   layout error: there is no free room to share. The intrinsic sizes measure such a track as
//!   `tracks::intrinsic_extent` does.
//! - **A total past the largest finite length.** An axis whose tracks and gaps sum to a length
//!   that is not finite is a layout error, in the layout, the dry layout and the intrinsic sizes,
//!   and a child's offset is held to the finite range (`finite_coordinate`), so no cell,
//!   offset or size the grid publishes is infinite.
//! - **Cells.** Each child is laid out under loose constraints of its cell's size and aligned in
//!   it by its own alignment or the grid's. Under `TextDirection::Rtl` column 0 is the rightmost
//!   and a directional alignment's start is the right edge.
//! - **Overflow.** When the tracks' floors exceed the maximum, a child lies outside the box; the
//!   grid then clips its children to its size under its `clip_behavior` (`crate::shown`).
//! - **Intrinsics and dry layout** run the same placement and resolution over the children's
//!   intrinsic sizes, so the dry size is the layout's size.

use flui_foundation::ShortSort as _;
use std::num::NonZeroUsize;

use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::paint::Clip;
use flui_painting::{Alignment, AlignmentDirectional, AlignmentGeometry};
use flui_rendering::{
    RenderError, RenderResult, RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext, PaintContext,
    },
    parent_data::ParentData,
    traits::{ContentFit, RenderBox, TextBaseline},
};

use super::tracks::{self, INLINE_TRACKS, IntrinsicQuery, TrackExtents, TrackSize};
use crate::shown::OverflowClip;
use smallvec::{SmallVec, smallvec};

/// Inline cell capacity for stack-resident placement and span scratch buffers.
const INLINE_CELLS: usize = 16;

type AxisTracks<'a> = SmallVec<[&'a TrackSize; INLINE_TRACKS]>;
type CellSpans = SmallVec<[(usize, usize); INLINE_CELLS]>;

/// The most tracks a [`RenderGrid`] holds on one axis, declared and implicit together. A grid
/// that declares more, or a child whose cell or span reaches past it, is a layout error: each
/// track is a slot in every pass, and an index an application computed wrongly would otherwise
/// allocate without bound.
pub const MAX_GRID_TRACKS: usize = 1 << 16;

/// Where a child of a [`RenderGrid`] sits: the cell it starts in, how many tracks it spans on
/// each axis (at least one) and how it is aligned in its cell.
///
/// A child that names neither a column nor a row is placed by the grid in the next free cells;
/// one that names only one of them starts at 0 on the other axis. Without an alignment the child
/// takes the grid's. The default spans one track on each axis and names nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridParentData {
    column: Option<usize>,
    row: Option<usize>,
    column_span: NonZeroUsize,
    row_span: NonZeroUsize,
    alignment: Option<AlignmentGeometry>,
}

impl GridParentData {
    /// A child placed by the grid, spanning one track on each axis, at the grid's alignment.
    pub const fn new() -> Self {
        Self {
            column: None,
            row: None,
            column_span: NonZeroUsize::MIN,
            row_span: NonZeroUsize::MIN,
            alignment: None,
        }
    }

    /// Starts the child at `column` (0-based).
    #[must_use]
    pub const fn column(mut self, column: usize) -> Self {
        self.column = Some(column);
        self
    }

    /// Starts the child at `row` (0-based).
    #[must_use]
    pub const fn row(mut self, row: usize) -> Self {
        self.row = Some(row);
        self
    }

    /// Spans `span` columns; 0 spans one.
    #[must_use]
    pub const fn column_span(mut self, span: usize) -> Self {
        self.column_span = at_least_one(span);
        self
    }

    /// Spans `span` rows; 0 spans one.
    #[must_use]
    pub const fn row_span(mut self, span: usize) -> Self {
        self.row_span = at_least_one(span);
        self
    }

    /// Aligns the child in its cell by `alignment` in place of the grid's.
    #[must_use]
    pub const fn alignment(mut self, alignment: AlignmentGeometry) -> Self {
        self.alignment = Some(alignment);
        self
    }

    /// Whether the child names its cell, and so is placed before the children that do not.
    const fn names_a_cell(&self) -> bool {
        self.column.is_some() || self.row.is_some()
    }
}

/// `span` as a span, 0 read as 1.
const fn at_least_one(span: usize) -> NonZeroUsize {
    match NonZeroUsize::new(span) {
        Some(span) => span,
        None => NonZeroUsize::MIN,
    }
}

impl Default for GridParentData {
    fn default() -> Self {
        Self::new()
    }
}

impl ParentData for GridParentData {
    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        if let Some(column) = &self.column {
            out.field("parent.column", column);
        }
        if let Some(row) = &self.row {
            out.field("parent.row", row);
        }
        if self.column_span.get() > 1 {
            out.field("parent.column_span", &self.column_span.get());
        }
        if self.row_span.get() > 1 {
            out.field("parent.row_span", &self.row_span.get());
        }
        match self.alignment {
            Some(AlignmentGeometry::Absolute(alignment)) => {
                out.field("parent.alignment", &alignment);
            }
            Some(AlignmentGeometry::Directional(alignment)) => {
                // Reported in the normalized coordinates of an `Alignment`, `x` standing for
                // the start component.
                out.field(
                    "parent.alignment_directional",
                    &Alignment::new(alignment.start, alignment.y),
                );
            }
            None => {}
        }
    }
}

/// The cells a child covers: its first column and row and how many of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Area {
    column: usize,
    row: usize,
    columns: usize,
    rows: usize,
}

impl Area {
    const fn column_end(&self) -> usize {
        self.column + self.columns
    }

    const fn row_end(&self) -> usize {
        self.row + self.rows
    }

    const fn overlaps(&self, other: &Area) -> bool {
        self.column < other.column_end()
            && other.column < self.column_end()
            && self.row < other.row_end()
            && other.row < self.row_end()
    }
}

/// Where each child sits, in child order, and how many tracks the grid holds on each axis.
#[derive(Debug)]
struct Placement {
    areas: SmallVec<[Area; INLINE_CELLS]>,
    columns: usize,
    rows: usize,
}

/// The children's areas for their parent data `specs`, on a grid that declares
/// `declared_columns` and `declared_rows` tracks.
fn place(
    specs: &[GridParentData],
    declared_columns: usize,
    declared_rows: usize,
) -> RenderResult<Placement> {
    if declared_columns > MAX_GRID_TRACKS || declared_rows > MAX_GRID_TRACKS {
        return Err(past_the_limit());
    }
    let mut areas: SmallVec<[Option<Area>; INLINE_CELLS]> = smallvec![None; specs.len()];
    // The areas the children name, with their child, which no other area may overlap.
    let mut named: SmallVec<[(usize, Area); INLINE_CELLS]> = SmallVec::new();
    let mut columns = declared_columns;

    for (child, spec) in specs.iter().enumerate() {
        if !spec.names_a_cell() {
            continue;
        }
        let area = within_limit(Area {
            column: spec.column.unwrap_or(0),
            row: spec.row.unwrap_or(0),
            columns: spec.column_span.get(),
            rows: spec.row_span.get(),
        })?;
        if let Some(&(other, _)) = named.iter().find(|(_, named)| named.overlaps(&area)) {
            tracing::warn!(
                first = other,
                second = child,
                "RenderGrid: children {other} and {child} name overlapping cells"
            );
            return Err(RenderError::contract_violation(
                "RenderGrid",
                "two children name overlapping cells; layering inside a cell is a Stack's job",
            ));
        }
        columns = columns.max(area.column_end());
        named.push((child, area));
        areas[child] = Some(area);
    }

    // The width the other children flow in: every one of their spans fits it. A span past the
    // limit is refused here, so the cursor arithmetic below stays within `2 * MAX_GRID_TRACKS`.
    for spec in specs.iter().filter(|spec| !spec.names_a_cell()) {
        let span = spec.column_span.get();
        if span > MAX_GRID_TRACKS {
            return Err(past_the_limit());
        }
        columns = columns.max(span);
    }

    // The flowed areas that reach past the cursor's row. A flowed area that ends at or before
    // that row lies behind the cursor and cannot block it, so it leaves this list when the
    // cursor moves to a new row; a search for a free run reads the named areas and these only.
    let mut open: SmallVec<[Area; INLINE_CELLS]> = SmallVec::new();
    let (mut row, mut column) = (0_usize, 0_usize);
    for (child, spec) in specs.iter().enumerate() {
        if spec.names_a_cell() {
            continue;
        }
        let (span_columns, span_rows) = (spec.column_span.get(), spec.row_span.get());
        // Whether the cursor scanned its row from column 0, and the lowest end of the areas
        // that blocked it there. A run the cursor skips lies inside the area that blocked it,
        // so a row scanned from column 0 is blocked at every column by areas that reach the
        // lowest of those ends: every row before it is blocked alike, and the cursor jumps to it
        // rather than probing each.
        let mut from_column_zero = column == 0;
        let mut lowest_end: Option<usize> = None;
        let area = loop {
            if column + span_columns > columns {
                row = match lowest_end {
                    Some(end) if from_column_zero => end,
                    _ => row + 1,
                };
                column = 0;
                from_column_zero = true;
                lowest_end = None;
                open.retain(|area| area.row_end() > row);
                continue;
            }
            let candidate = within_limit(Area {
                column,
                row,
                columns: span_columns,
                rows: span_rows,
            })?;
            let blocking = named
                .iter()
                .map(|(_, area)| area)
                .chain(open.iter())
                .find(|area| area.overlaps(&candidate));
            match blocking {
                // The blocking area ends past `column` and past `row`, since it overlaps a run
                // starting there.
                Some(blocking) => {
                    column = blocking.column_end();
                    lowest_end = Some(
                        lowest_end.map_or(blocking.row_end(), |end| end.min(blocking.row_end())),
                    );
                }
                None => break candidate,
            }
        };
        column = area.column_end();
        open.push(area);
        areas[child] = Some(area);
    }

    let areas: SmallVec<[Area; INLINE_CELLS]> = areas
        .into_iter()
        .map(|area| area.expect("BUG: every child is placed by one of the two passes"))
        .collect();
    let rows = areas
        .iter()
        .map(Area::row_end)
        .fold(declared_rows, usize::max);
    Ok(Placement {
        areas,
        columns,
        rows,
    })
}

/// `area` when it ends within [`MAX_GRID_TRACKS`] on both axes.
fn within_limit(area: Area) -> RenderResult<Area> {
    if area.column.saturating_add(area.columns) > MAX_GRID_TRACKS
        || area.row.saturating_add(area.rows) > MAX_GRID_TRACKS
    {
        return Err(past_the_limit());
    }
    Ok(area)
}

fn past_the_limit() -> RenderError {
    RenderError::contract_violation("RenderGrid", "a cell lies past MAX_GRID_TRACKS")
}

/// `total` when it is finite: the tracks and gaps of an axis that sum past the largest finite
/// length (a gap of `1e308` between three tracks, a `Fixed(f64::MAX)` beside another track) are
/// refused, so no cell or size the grid publishes is infinite.
fn finite_total(total: f64) -> RenderResult<f64> {
    if total.is_finite() {
        Ok(total)
    } else {
        Err(RenderError::contract_violation(
            "RenderGrid",
            "its tracks and gaps sum past the largest finite length",
        ))
    }
}

/// `start + along` held to the finite range: a child aligned past a cell whose finite extent is
/// near the largest finite length (an alignment of 3 in a track of `1e308`) sits at that length,
/// not at an infinity, and a NaN alignment leaves the child at `start`. The tracks are finite
/// ([`finite_total`]), so only the alignment's product can leave the range.
fn finite_coordinate(start: f64, along: f64) -> f64 {
    let coordinate = start + along;
    if coordinate.is_nan() {
        start
    } else {
        coordinate.clamp(-f64::MAX, f64::MAX)
    }
}

/// What a grid asks of a child while it sizes its tracks.
#[derive(Debug, Clone, Copy)]
enum ChildExtent {
    /// The child's intrinsic width of a kind, at an unbounded height.
    Width(IntrinsicQuery),
    /// The child's intrinsic height of a kind, at a width.
    Height(f64, IntrinsicQuery),
}

/// Generates the measuring closure of a query context that offers the four intrinsic probes.
macro_rules! measure_with {
    ($ctx:expr) => {
        |child: usize, extent: ChildExtent| match extent {
            ChildExtent::Width(IntrinsicQuery::Min) => {
                $ctx.child_min_intrinsic_width(child, f64::INFINITY)
            }
            ChildExtent::Width(IntrinsicQuery::Max) => {
                $ctx.child_max_intrinsic_width(child, f64::INFINITY)
            }
            ChildExtent::Height(width, IntrinsicQuery::Min) => {
                $ctx.child_min_intrinsic_height(child, width)
            }
            ChildExtent::Height(width, IntrinsicQuery::Max) => {
                $ctx.child_max_intrinsic_height(child, width)
            }
        }
    };
}

/// The content extent of each of `tracks` for `kind`: the largest `kind` extent of the children
/// that span the track alone, grown by the shares of the children that span several tracks.
/// `spans` holds each child's first track and span on this axis; `available` is the room a
/// fraction is a share of (the maximum less the gaps); `extent_of(child, kind)` measures a child.
/// Only a child that spans a content track is measured.
fn content_extents(
    tracks: &[&TrackSize],
    gap: f64,
    available: f64,
    spans: &[(usize, usize)],
    kind: IntrinsicQuery,
    extent_of: &mut impl FnMut(usize, IntrinsicQuery) -> RenderResult<f64>,
) -> RenderResult<TrackExtents> {
    let mut content: TrackExtents = smallvec![0.0_f64; tracks.len()];
    let mut finite_extent_of = |child: usize| -> RenderResult<f64> {
        let extent = extent_of(child, kind)?;
        Ok(if extent.is_finite() { extent } else { 0.0 })
    };

    for (child, &(start, span)) in spans.iter().enumerate() {
        if span == 1 && tracks[start].reads_content() {
            content[start] = content[start].max(finite_extent_of(child)?);
        }
    }

    let mut spanning: SmallVec<[usize; INLINE_CELLS]> = (0..spans.len())
        .filter(|&child| {
            let (start, span) = spans[child];
            span > 1
                && tracks[start..start + span]
                    .iter()
                    .any(|t| t.reads_content())
        })
        .collect();
    spanning.sort_short_by_key(|&child| spans[child].1);
    for child in spanning {
        let (start, span) = spans[child];
        let wanted = finite_extent_of(child)?;
        let mut taken = tracks::gaps_between(span, gap);
        let mut growable = 0_usize;
        for (track, size) in tracks.iter().enumerate().skip(start).take(span) {
            let (extent, flex) =
                size.extent(track, available, kind, &mut |track, _| Ok(content[track]))?;
            taken += extent;
            if size.reads_content() || flex.is_some() {
                growable += 1;
            }
        }
        let excess = wanted - taken;
        if excess > 0.0 {
            // At least the content track that put the child on this list can grow.
            let share = excess / growable as f64;
            for (track, size) in tracks.iter().enumerate().skip(start).take(span) {
                if size.reads_content() {
                    content[track] += share;
                }
            }
        }
    }
    Ok(content)
}

/// The extent of the tracks `start..start + span` of `extents` and the gaps between them.
fn span_extent(extents: &[f64], start: usize, span: usize, gap: f64) -> f64 {
    extents[start..start + span].iter().sum::<f64>() + tracks::gaps_between(span, gap)
}

/// The start of each track, from 0, with `gap` between neighbours.
fn starts(extents: &[f64], gap: f64) -> TrackExtents {
    let mut starts = TrackExtents::with_capacity(extents.len());
    let mut at = 0.0_f64;
    for extent in extents {
        starts.push(at);
        at += extent + gap;
    }
    starts
}

/// A grid's tracks once sized, and where each child's cell lies.
#[derive(Debug)]
struct SizedTracks {
    placement: Placement,
    widths: TrackExtents,
    heights: TrackExtents,
}

impl SizedTracks {
    /// The tracks and gaps together.
    fn content_size(&self, column_gap: f64, row_gap: f64) -> Size {
        Size::new(
            span_extent(&self.widths, 0, self.widths.len(), column_gap),
            span_extent(&self.heights, 0, self.heights.len(), row_gap),
        )
    }
}

/// Vertical interval and contiguous child range of one row in row-major order,
/// stored in ascending `top` order for binary-search hit testing (ADR-0440).
#[derive(Debug, Clone, Copy)]
struct HitRow {
    top: f64,
    height: f64,
    first_child: usize,
    child_count: usize,
}

/// Lays its children out on a grid of column and row tracks (the module documentation gives the
/// placement and sizing rules). Each child's [`GridParentData`] names its cell, spans and
/// alignment.
///
/// Defaults: no declared tracks, implicit tracks sized to their content, no gaps, children at
/// the top start of their cells, `TextDirection::Ltr` and `Clip::HardEdge`.
#[derive(Debug, Clone)]
pub struct RenderGrid {
    columns: Vec<TrackSize>,
    rows: Vec<TrackSize>,
    implicit_track: TrackSize,
    column_gap: f64,
    row_gap: f64,
    alignment: AlignmentGeometry,
    text_direction: TextDirection,
    clip_behavior: Clip,
    /// Whether a child lies outside the box, written by `perform_layout` alone
    /// (`crate::shown`).
    overflow: OverflowClip,
    /// The highest child baseline of the last layout, alphabetic and ideographic.
    reported_baselines: [Option<f64>; 2],
    /// Row intervals from the last layout when every child has a single-row
    /// span, stays inside its cell, and appears in row-major order, used by
    /// `hit_test` (ADR-0440).
    hit_rows: SmallVec<[HitRow; 8]>,
}

impl RenderGrid {
    /// A grid with the defaults the type documents.
    pub fn new() -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            implicit_track: TrackSize::Intrinsic { flex: None },
            column_gap: 0.0,
            row_gap: 0.0,
            alignment: AlignmentGeometry::Directional(AlignmentDirectional::TOP_START),
            text_direction: TextDirection::Ltr,
            clip_behavior: Clip::HardEdge,
            overflow: OverflowClip::new(),
            reported_baselines: [None; 2],
            hit_rows: SmallVec::new(),
        }
    }

    /// Builder: the declared column tracks, from the start edge.
    #[must_use]
    pub fn with_columns(mut self, columns: Vec<TrackSize>) -> Self {
        self.columns = columns;
        self
    }

    /// Builder: the declared row tracks, from the top.
    #[must_use]
    pub fn with_rows(mut self, rows: Vec<TrackSize>) -> Self {
        self.rows = rows;
        self
    }

    /// Builder: the size of each track a child adds past the declared ones.
    #[must_use]
    pub fn with_implicit_track(mut self, track: TrackSize) -> Self {
        self.implicit_track = track;
        self
    }

    /// Builder: the gap between neighbouring columns, in logical pixels.
    #[must_use]
    pub fn with_column_gap(mut self, gap: f64) -> Self {
        self.column_gap = valid_gap(gap);
        self
    }

    /// Builder: the gap between neighbouring rows, in logical pixels.
    #[must_use]
    pub fn with_row_gap(mut self, gap: f64) -> Self {
        self.row_gap = valid_gap(gap);
        self
    }

    /// Builder: the alignment of a child in its cell when its parent data names none.
    #[must_use]
    pub fn with_alignment(mut self, alignment: AlignmentGeometry) -> Self {
        self.alignment = alignment;
        self
    }

    /// Builder: the reading direction, which decides the edge column 0 sits against.
    #[must_use]
    pub fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = text_direction;
        self
    }

    /// Builder: how children that lie outside the box are clipped.
    #[must_use]
    pub fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Whether a child of the last layout lies outside the box: `true` before the first layout
    /// and after one that failed, that a descendant degraded or whose size the walk refused.
    pub fn has_visual_overflow(&self) -> bool {
        self.overflow.clips()
    }

    /// Updates the declared columns and reports layout when changed.
    pub fn set_columns(&mut self, columns: Vec<TrackSize>) -> RenderUpdateImpact {
        if self.columns == columns {
            return RenderUpdateImpact::NONE;
        }
        self.columns = columns;
        RenderUpdateImpact::LAYOUT
    }

    /// Updates the declared rows and reports layout when changed.
    pub fn set_rows(&mut self, rows: Vec<TrackSize>) -> RenderUpdateImpact {
        if self.rows == rows {
            return RenderUpdateImpact::NONE;
        }
        self.rows = rows;
        RenderUpdateImpact::LAYOUT
    }

    /// Updates the implicit track size and reports layout when changed.
    pub fn set_implicit_track(&mut self, track: TrackSize) -> RenderUpdateImpact {
        if self.implicit_track == track {
            return RenderUpdateImpact::NONE;
        }
        self.implicit_track = track;
        RenderUpdateImpact::LAYOUT
    }

    /// Updates the column gap and reports layout when changed.
    pub fn set_column_gap(&mut self, gap: f64) -> RenderUpdateImpact {
        let gap = valid_gap(gap);
        if self.column_gap == gap {
            return RenderUpdateImpact::NONE;
        }
        self.column_gap = gap;
        RenderUpdateImpact::LAYOUT
    }

    /// Updates the row gap and reports layout when changed.
    pub fn set_row_gap(&mut self, gap: f64) -> RenderUpdateImpact {
        let gap = valid_gap(gap);
        if self.row_gap == gap {
            return RenderUpdateImpact::NONE;
        }
        self.row_gap = gap;
        RenderUpdateImpact::LAYOUT
    }

    /// Updates the default cell alignment and reports layout when changed.
    pub fn set_alignment(&mut self, alignment: AlignmentGeometry) -> RenderUpdateImpact {
        if self.alignment == alignment {
            return RenderUpdateImpact::NONE;
        }
        self.alignment = alignment;
        RenderUpdateImpact::LAYOUT
    }

    /// Updates the reading direction and reports layout when changed.
    pub fn set_text_direction(&mut self, text_direction: TextDirection) -> RenderUpdateImpact {
        if self.text_direction == text_direction {
            return RenderUpdateImpact::NONE;
        }
        self.text_direction = text_direction;
        RenderUpdateImpact::LAYOUT
    }

    /// Updates the clip behavior; reports paint and semantics, since the clip also bounds the
    /// children's semantics.
    pub fn set_clip_behavior(&mut self, clip_behavior: Clip) -> RenderUpdateImpact {
        if self.clip_behavior == clip_behavior {
            return RenderUpdateImpact::NONE;
        }
        self.clip_behavior = clip_behavior;
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    }

    /// The tracks of an axis that holds `count`: the declared ones, then implicit ones.
    fn axis_tracks<'a>(&'a self, declared: &'a [TrackSize], count: usize) -> AxisTracks<'a> {
        (0..count)
            .map(|index| declared.get(index).unwrap_or(&self.implicit_track))
            .collect()
    }

    /// Refuses a flexing track on an axis whose maximum is unbounded.
    fn check_bounded(
        &self,
        placement: &Placement,
        constraints: BoxConstraints,
    ) -> RenderResult<()> {
        let unbounded_flex = |declared: &[TrackSize], count: usize, max: f64| {
            !max.is_finite()
                && (0..count)
                    .any(|index| declared.get(index).unwrap_or(&self.implicit_track).flexes())
        };
        if unbounded_flex(&self.columns, placement.columns, constraints.max_width)
            || unbounded_flex(&self.rows, placement.rows, constraints.max_height)
        {
            return Err(RenderError::unbounded_constraint("RenderGrid"));
        }
        Ok(())
    }

    /// Places the children, refuses a flexing track on an unbounded axis and sizes the tracks for
    /// `constraints`, measuring each child through `measure`.
    fn size_tracks(
        &self,
        specs: &[GridParentData],
        constraints: BoxConstraints,
        measure: &mut impl FnMut(usize, ChildExtent) -> RenderResult<f64>,
    ) -> RenderResult<SizedTracks> {
        let placement = place(specs, self.columns.len(), self.rows.len())?;
        self.check_bounded(&placement, constraints)?;
        let widths = self.resolve_columns(
            &placement,
            constraints.min_width,
            constraints.max_width,
            measure,
        )?;
        let rows = self.axis_tracks(&self.rows, placement.rows);
        let row_spans = row_spans(&placement);
        let row_room = tracks::room(rows.len(), self.row_gap, constraints.max_height);
        let mut height_of = |child: usize, kind| {
            measure(
                child,
                ChildExtent::Height(self.cell_width(&placement, &widths, child), kind),
            )
        };
        let row_min = content_extents(
            &rows,
            self.row_gap,
            row_room,
            &row_spans,
            IntrinsicQuery::Min,
            &mut height_of,
        )?;
        let row_max = content_extents(
            &rows,
            self.row_gap,
            row_room,
            &row_spans,
            IntrinsicQuery::Max,
            &mut height_of,
        )?;
        let heights = tracks::resolve(
            rows.iter().copied(),
            self.row_gap,
            constraints.min_height,
            constraints.max_height,
            |track, kind| Ok(pick(&row_min, &row_max, track, kind)),
        )?;
        finite_total(span_extent(&heights, 0, heights.len(), self.row_gap))?;
        Ok(SizedTracks {
            placement,
            widths,
            heights,
        })
    }

    /// The column widths for a grid between `min_width` and `max_width`, refused when they and
    /// their gaps sum past the largest finite length.
    fn resolve_columns(
        &self,
        placement: &Placement,
        min_width: f64,
        max_width: f64,
        measure: &mut impl FnMut(usize, ChildExtent) -> RenderResult<f64>,
    ) -> RenderResult<TrackExtents> {
        let columns = self.axis_tracks(&self.columns, placement.columns);
        let column_spans = column_spans(placement);
        let column_room = tracks::room(columns.len(), self.column_gap, max_width);
        let mut width_of = |child: usize, kind| measure(child, ChildExtent::Width(kind));
        let column_min = content_extents(
            &columns,
            self.column_gap,
            column_room,
            &column_spans,
            IntrinsicQuery::Min,
            &mut width_of,
        )?;
        let column_max = content_extents(
            &columns,
            self.column_gap,
            column_room,
            &column_spans,
            IntrinsicQuery::Max,
            &mut width_of,
        )?;
        let widths = tracks::resolve(
            columns.iter().copied(),
            self.column_gap,
            min_width,
            max_width,
            |track, kind| Ok(pick(&column_min, &column_max, track, kind)),
        )?;
        // The one check of the columns' total, for the layout, the dry layout and the
        // intrinsic height alike.
        finite_total(span_extent(&widths, 0, widths.len(), self.column_gap))?;
        Ok(widths)
    }

    /// The width of the columns `child` spans.
    fn cell_width(&self, placement: &Placement, widths: &[f64], child: usize) -> f64 {
        let area = placement.areas[child];
        span_extent(widths, area.column, area.columns, self.column_gap)
    }

    /// The cell for `area` in the box of `size`, given precomputed `lefts` and `tops`.
    fn cell_rect(
        &self,
        sized: &SizedTracks,
        size: Size,
        lefts: &[f64],
        tops: &[f64],
        area: Area,
    ) -> Rect {
        let width = span_extent(&sized.widths, area.column, area.columns, self.column_gap);
        let height = span_extent(&sized.heights, area.row, area.rows, self.row_gap);
        let left = match self.text_direction {
            TextDirection::Ltr => lefts[area.column],
            TextDirection::Rtl => size.width - lefts[area.column] - width,
        };
        Rect::from_ltwh(left, tops[area.row], width, height)
    }

    /// Where a child of `child_size` sits in `cell` under its parent data `spec`, each
    /// coordinate held finite ([`finite_coordinate`]).
    fn child_offset(&self, spec: &GridParentData, cell: Rect, child_size: Size) -> Offset {
        let alignment = spec
            .alignment
            .unwrap_or(self.alignment)
            .resolve(self.text_direction);
        let free = Size::new(
            cell.width() - child_size.width,
            cell.height() - child_size.height,
        );
        let along = alignment.along_size(free);
        Offset::new(
            finite_coordinate(cell.left(), along.dx),
            finite_coordinate(cell.top(), along.dy),
        )
    }

    /// The grid's intrinsic width of `kind`.
    fn intrinsic_width(
        &self,
        specs: &[GridParentData],
        kind: IntrinsicQuery,
        measure: &mut impl FnMut(usize, ChildExtent) -> RenderResult<f64>,
    ) -> RenderResult<f64> {
        let placement = place(specs, self.columns.len(), self.rows.len())?;
        let columns = self.axis_tracks(&self.columns, placement.columns);
        let content = content_extents(
            &columns,
            self.column_gap,
            f64::INFINITY,
            &column_spans(&placement),
            kind,
            &mut |child, kind| measure(child, ChildExtent::Width(kind)),
        )?;
        finite_total(tracks::intrinsic_extent(
            columns.iter().copied(),
            self.column_gap,
            kind,
            |track, _| Ok(content[track]),
        )?)
    }

    /// The grid's intrinsic height of `kind` at `width`: its columns resolved for that width
    /// (any width when it is unbounded), then its rows' intrinsic extent.
    fn intrinsic_height(
        &self,
        specs: &[GridParentData],
        width: f64,
        kind: IntrinsicQuery,
        measure: &mut impl FnMut(usize, ChildExtent) -> RenderResult<f64>,
    ) -> RenderResult<f64> {
        let placement = place(specs, self.columns.len(), self.rows.len())?;
        let (min_width, max_width) = if width.is_finite() {
            (width, width)
        } else {
            (0.0, f64::INFINITY)
        };
        let widths = self.resolve_columns(&placement, min_width, max_width, measure)?;
        let rows = self.axis_tracks(&self.rows, placement.rows);
        let content = content_extents(
            &rows,
            self.row_gap,
            f64::INFINITY,
            &row_spans(&placement),
            kind,
            &mut |child, kind| {
                measure(
                    child,
                    ChildExtent::Height(self.cell_width(&placement, &widths, child), kind),
                )
            },
        )?;
        finite_total(tracks::intrinsic_extent(
            rows.iter().copied(),
            self.row_gap,
            kind,
            |track, _| Ok(content[track]),
        )?)
    }

    /// Lays the children out and returns the grid's size and whether a child lies outside it.
    fn lay_out(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, GridParentData>,
    ) -> RenderResult<(Size, bool)> {
        self.reported_baselines = [None; 2];
        let constraints = *ctx.constraints();
        let specs = specs_of(ctx.child_count(), |child| ctx.child_parent_data(child));
        let sized = self.size_tracks(&specs, constraints, &mut measure_with!(ctx))?;
        let size = constraints.constrain(sized.content_size(self.column_gap, self.row_gap));

        let lefts = starts(&sized.widths, self.column_gap);
        let tops = starts(&sized.heights, self.row_gap);
        let mut overflows = false;
        let mut baselines: [Option<f64>; 2] = [None; 2];
        let mut hit_rows: SmallVec<[HitRow; 8]> = SmallVec::new();
        let mut row_ordered = true;
        let mut prev_pos: Option<(usize, usize)> = None;
        for (child, &area) in sized.placement.areas.iter().enumerate() {
            let cell = self.cell_rect(&sized, size, &lefts, &tops, area);
            let child_size = ctx.layout_child(child, BoxConstraints::loose(cell.size()))?;
            let offset = self.child_offset(&specs[child], cell, child_size);
            ctx.position_child(child, offset);
            overflows |= OverflowClip::leaves(size, offset, child_size);
            if row_ordered {
                let alignment = specs[child]
                    .alignment
                    .unwrap_or(self.alignment)
                    .resolve(self.text_direction);
                let stays_in_cell = alignment.x >= -1.0
                    && alignment.x <= 1.0
                    && alignment.y >= -1.0
                    && alignment.y <= 1.0
                    && child_size.width <= cell.width()
                    && child_size.height <= cell.height();
                if area.rows != 1 || !stays_in_cell {
                    row_ordered = false;
                } else {
                    match prev_pos {
                        None => {
                            hit_rows.push(HitRow {
                                top: tops[area.row],
                                height: sized.heights[area.row],
                                first_child: child,
                                child_count: 1,
                            });
                        }
                        Some((prev_row, prev_col))
                            if area.row == prev_row && area.column > prev_col =>
                        {
                            if let Some(last) = hit_rows.last_mut() {
                                last.child_count += 1;
                            }
                        }
                        Some((prev_row, _)) if area.row > prev_row => {
                            hit_rows.push(HitRow {
                                top: tops[area.row],
                                height: sized.heights[area.row],
                                first_child: child,
                                child_count: 1,
                            });
                        }
                        _ => {
                            row_ordered = false;
                        }
                    }
                    prev_pos = Some((area.row, area.column));
                }
            }
            for (slot, kind) in [TextBaseline::Alphabetic, TextBaseline::Ideographic]
                .into_iter()
                .enumerate()
            {
                if let Some(line) = ctx.child_distance_to_actual_baseline(child, kind)? {
                    baselines[slot] =
                        Some(highest(baselines[slot], finite_coordinate(offset.dy, line)));
                }
            }
        }
        self.reported_baselines = baselines;
        if row_ordered {
            self.hit_rows = hit_rows;
        }
        Ok((size, overflows))
    }
}

impl Default for RenderGrid {
    fn default() -> Self {
        Self::new()
    }
}

/// `gap` when it is a finite length of at least zero, else zero.
fn valid_gap(gap: f64) -> f64 {
    if gap.is_finite() && gap > 0.0 {
        gap
    } else {
        0.0
    }
}

/// The higher (smaller) of a baseline found so far and `line`.
fn highest(found: Option<f64>, line: f64) -> f64 {
    found.map_or(line, |found| found.min(line))
}

/// Each child's first column and span.
fn column_spans(placement: &Placement) -> CellSpans {
    placement
        .areas
        .iter()
        .map(|area| (area.column, area.columns))
        .collect()
}

/// Each child's first row and span.
fn row_spans(placement: &Placement) -> CellSpans {
    placement
        .areas
        .iter()
        .map(|area| (area.row, area.rows))
        .collect()
}

/// The content extent of `track` for `kind`.
fn pick(min: &[f64], max: &[f64], track: usize, kind: IntrinsicQuery) -> f64 {
    match kind {
        IntrinsicQuery::Min => min[track],
        IntrinsicQuery::Max => max[track],
    }
}

/// The parent data of each of `count` children read through `read`, the default for a child
/// with none of this type.
fn specs_of<'a>(
    count: usize,
    read: impl Fn(usize) -> Option<&'a GridParentData>,
) -> SmallVec<[GridParentData; INLINE_CELLS]> {
    (0..count)
        .map(|child| read(child).copied().unwrap_or_default())
        .collect()
}

impl flui_foundation::inspect::Inspect for RenderGrid {
    fn kind(&self) -> &'static str {
        "RenderGrid"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("columns", &self.columns.len());
        out.field("rows", &self.rows.len());
        // `TrackSize` is a recursive enum (`Max`/`Min` box two more) with no single typed
        // value, so the track lists and the implicit track are `Debug` fields.
        for (name, tracks) in [("column_tracks", &self.columns), ("row_tracks", &self.rows)] {
            #[expect(
                deprecated,
                reason = "TrackSize carries fractions and nested sizes, with no single typed value"
            )]
            out.value(
                name,
                flui_foundation::inspect::Value::Debug(flui_foundation::inspect::Untyped::new(
                    tracks,
                )),
            );
        }
        #[expect(
            deprecated,
            reason = "TrackSize carries fractions and nested sizes, with no single typed value"
        )]
        out.value(
            "implicit_track",
            flui_foundation::inspect::Value::Debug(flui_foundation::inspect::Untyped::new(
                &self.implicit_track,
            )),
        );
        out.field("column_gap", &self.column_gap)
            .unit(flui_foundation::inspect::Unit::LogicalPx);
        out.field("row_gap", &self.row_gap)
            .unit(flui_foundation::inspect::Unit::LogicalPx);
        match self.alignment {
            AlignmentGeometry::Absolute(alignment) => {
                out.field("alignment", &alignment)
                    .unit(flui_foundation::inspect::Unit::Fraction);
            }
            AlignmentGeometry::Directional(alignment) => {
                // Reported in the normalized coordinates of an `Alignment`, `x` standing for
                // the start component, as `GridParentData` reports its own.
                out.field(
                    "alignment_directional",
                    &Alignment::new(alignment.start, alignment.y),
                )
                .unit(flui_foundation::inspect::Unit::Fraction);
            }
        }
        out.field("text_direction", &self.text_direction);
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl RenderBox for RenderGrid {
    type Arity = Variable;
    type ParentData = GridParentData;
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn inspect_layout(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("has_visual_overflow", &self.overflow.clips());
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, GridParentData>,
    ) -> RenderResult<Size> {
        self.overflow.begin();
        self.hit_rows.clear();
        let laid_out = self.lay_out(ctx);
        let result = self.overflow.commit(ctx, laid_out);
        if result.is_err() {
            self.hit_rows.clear();
        }
        result
    }

    fn content_fit(&self, _size: Size) -> ContentFit {
        ContentFit::HoldsChildren
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let specs = specs_of(ctx.child_count(), |child| {
            ctx.child_parent_data_as::<GridParentData>(child)
        });
        let sized = self.size_tracks(&specs, constraints, &mut measure_with!(ctx))?;
        Ok(constraints.constrain(sized.content_size(self.column_gap, self.row_gap)))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        let specs = specs_of(ctx.child_count(), |child| {
            ctx.child_parent_data_as::<GridParentData>(child)
        });
        let sized = self.size_tracks(&specs, constraints, &mut measure_with!(ctx))?;
        let size = constraints.constrain(sized.content_size(self.column_gap, self.row_gap));
        let lefts = starts(&sized.widths, self.column_gap);
        let tops = starts(&sized.heights, self.row_gap);
        let mut found = None;
        for (child, &area) in sized.placement.areas.iter().enumerate() {
            let cell = self.cell_rect(&sized, size, &lefts, &tops, area);
            let child_constraints = BoxConstraints::loose(cell.size());
            let Some(line) = ctx.child_dry_baseline(child, child_constraints, baseline)? else {
                continue;
            };
            let child_size = ctx.child_dry_layout(child, child_constraints)?;
            let offset = self.child_offset(&specs[child], cell, child_size);
            found = Some(highest(found, finite_coordinate(offset.dy, line)));
        }
        Ok(found)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        Ok(self.reported_baselines[match baseline {
            TextBaseline::Alphabetic => 0,
            TextBaseline::Ideographic => 1,
        }])
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let specs = specs_of(ctx.child_count(), |child| {
            ctx.child_parent_data_as::<GridParentData>(child)
        });
        self.intrinsic_width(&specs, IntrinsicQuery::Min, &mut measure_with!(ctx))
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let specs = specs_of(ctx.child_count(), |child| {
            ctx.child_parent_data_as::<GridParentData>(child)
        });
        self.intrinsic_width(&specs, IntrinsicQuery::Max, &mut measure_with!(ctx))
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let specs = specs_of(ctx.child_count(), |child| {
            ctx.child_parent_data_as::<GridParentData>(child)
        });
        self.intrinsic_height(&specs, width, IntrinsicQuery::Min, &mut measure_with!(ctx))
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let specs = specs_of(ctx.child_count(), |child| {
            ctx.child_parent_data_as::<GridParentData>(child)
        });
        self.intrinsic_height(&specs, width, IntrinsicQuery::Max, &mut measure_with!(ctx))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        // Child order is the paint order, the reading order: a child aligned past its cell (an
        // alignment beyond -1..=1) paints over the earlier children it reaches, and `hit_test`
        // tries the children from the last for the same reason.
        if let Some(bounds) = self.overflow.clip(self.clip_behavior, ctx.size()) {
            ctx.with_clip_rect(bounds, self.clip_behavior, PaintContext::paint_children);
        } else {
            ctx.paint_children();
        }
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        self.overflow.clip(self.clip_behavior, size)
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, GridParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        if !self.hit_rows.is_empty()
            && let Some(hit) = self.hit_test_rows_in_sequence(ctx)
        {
            return hit;
        }
        (0..ctx.child_count())
            .rev()
            .any(|child| ctx.hit_test_child_at_layout_offset(child))
    }
}

impl RenderGrid {
    /// Binary-searches `self.hit_rows` vertically and searches each candidate
    /// row's children along the horizontal axis when the walk lent laid-out
    /// child rects (ADR-0440). Returns `None` when rects are not lent or a
    /// child has no rect, telling `hit_test` to fall back to scanning.
    fn hit_test_rows_in_sequence(
        &self,
        ctx: &mut BoxHitTestContext<'_, Variable, GridParentData>,
    ) -> Option<bool> {
        let dy = ctx.position().dy;
        let first_after = self.hit_rows.partition_point(|row| row.top <= dy);
        if first_after == 0 {
            return ctx.try_hit_test_children_in_sequence(
                0..0,
                flui_foundation::geometry::Axis::Horizontal,
            );
        }
        let mut rank = first_after;
        let mut non_empty = 0;
        while rank > 0 && non_empty < 2 {
            rank -= 1;
            let row = self.hit_rows[rank];
            if row.height > 0.0 {
                non_empty += 1;
            }
            if ctx.try_hit_test_children_in_sequence(
                row.first_child..row.first_child + row.child_count,
                flui_foundation::geometry::Axis::Horizontal,
            )? {
                return Some(true);
            }
        }
        Some(false)
    }
}
