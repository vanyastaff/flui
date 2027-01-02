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
//!   `tracks::unbounded_extents` does.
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

use std::num::NonZeroUsize;
use std::rc::Rc;

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{DebugField, Fields, Inspect, Unit, Value};
use flui_foundation::{ShortSort as _, TextDirection};
use flui_painting::paint::Clip;
use flui_painting::{Alignment, AlignmentDirectional, AlignmentGeometry};
use flui_rendering::layout::{
    BoxLayout, End, Hooks, Kept, KidsOf, LayoutContext, Limit, Line, Many, Render, RenderConfig,
    Room, Runs,
};
use flui_rendering::parent_data::ParentData;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::{RenderError, RenderResult};
use smallvec::{SmallVec, smallvec};

use super::gap::gap;
use super::tracks::{self, INLINE_TRACKS, TrackExtents, TrackSize};
use crate::proxy::clip::behavior_change;
use crate::shown::clip_to_box;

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

/// Exact sequential overlap finder, called straight on small grids (`<= INLINE_CELLS`
/// with zero heap allocation) and as the exact `(first, second)` child-index
/// tie-breaker once [`has_large_overlap`] detects a conflict on larger grids.
fn first_child_order_overlap(named: &[(usize, Area)]) -> Option<(usize, usize)> {
    for (idx, &(child, area)) in named.iter().enumerate() {
        if let Some(&(other, _)) = named[..idx].iter().find(|(_, prev)| prev.overlaps(&area)) {
            return Some((other, child));
        }
    }
    None
}

/// `O(M log M)` 2D rectangle overlap sweep for `M > INLINE_CELLS`.
///
/// Sorts explicit cells by `(row, column)` and maintains the active spans
/// crossing `area.row` as disjoint 1D column intervals in a `BTreeMap` plus a
/// min-heap of `(row_end, column)` expirations, so both tall (`M x 1`) and wide
/// (`1 x M`) valid grids validate in `O(M log M)` worst-case time.
fn has_large_overlap(sorted_by_row: &[(usize, Area)]) -> bool {
    use std::cmp::Reverse;
    use std::collections::{BTreeMap, BinaryHeap};

    let mut active_cols: BTreeMap<usize, Area> = BTreeMap::new();
    let mut expirations: BinaryHeap<Reverse<(usize, usize)>> =
        BinaryHeap::with_capacity(sorted_by_row.len());

    for &(_, area) in sorted_by_row {
        while let Some(&Reverse((end_row, col))) = expirations.peek() {
            if end_row > area.row {
                break;
            }
            expirations.pop();
            active_cols.remove(&col);
        }
        if active_cols
            .range(..=area.column)
            .next_back()
            .is_some_and(|(_, prev)| prev.column_end() > area.column)
        {
            return true;
        }
        if active_cols
            .range(area.column..area.column_end())
            .next()
            .is_some()
        {
            return true;
        }
        active_cols.insert(area.column, area);
        expirations.push(Reverse((area.row_end(), area.column)));
    }
    false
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
    let mut deferred_limit_err: Option<RenderError> = None;
    let mut has_flow = false;

    for (child, spec) in specs.iter().enumerate() {
        if !spec.names_a_cell() {
            has_flow = true;
            continue;
        }
        let area = match within_limit(Area {
            column: spec.column.unwrap_or(0),
            row: spec.row.unwrap_or(0),
            columns: spec.column_span.get(),
            rows: spec.row_span.get(),
        }) {
            Ok(area) => area,
            Err(err) => {
                // Stop collecting before `child` so any overlap among `0..child`
                // still reports ahead of this limit error, matching sequential order.
                deferred_limit_err = Some(err);
                break;
            }
        };
        columns = columns.max(area.column_end());
        named.push((child, area));
        areas[child] = Some(area);
    }

    if named.len() <= INLINE_CELLS {
        if let Some((first, second)) = first_child_order_overlap(&named) {
            return Err(RenderError::OverlappingChildren {
                render_object: "RenderGrid",
                first,
                second,
            });
        }
        if let Some(err) = deferred_limit_err {
            return Err(err);
        }
        if has_flow && named.len() > 1 {
            named.sort_short_by_key(|(_, area)| area.row);
        }
    } else {
        let mut sorted = named.clone();
        sorted.sort_short_by_key(|&(child, area)| (area.row, area.column, child));
        if has_large_overlap(&sorted)
            && let Some((first, second)) = first_child_order_overlap(&named)
        {
            return Err(RenderError::OverlappingChildren {
                render_object: "RenderGrid",
                first,
                second,
            });
        }
        if let Some(err) = deferred_limit_err {
            return Err(err);
        }
        named = sorted;
    }

    if has_flow {
        // The width the other children flow in: every one of their spans fits it. A span past the
        // limit is refused here, so the cursor arithmetic below stays within `2 * MAX_GRID_TRACKS`.
        for spec in specs.iter().filter(|spec| !spec.names_a_cell()) {
            let span = spec.column_span.get();
            if span > MAX_GRID_TRACKS {
                return Err(past_the_limit());
            }
            columns = columns.max(span);
        }

        // The areas (both flowed and explicit named ones starting at or before `row`)
        // that reach past the cursor's row. Any area ending at or before `row` lies
        // behind the cursor and leaves `open` when `row` advances; tall auto-flow
        // candidates (`span_rows > 1`) also peek ahead in `named[named_cursor..]` only
        // while `area.row < candidate.row_end()`.
        let mut open: SmallVec<[Area; INLINE_CELLS]> = SmallVec::new();
        let mut named_cursor = 0_usize;
        let advance_named =
            |row: usize, cursor: &mut usize, open: &mut SmallVec<[Area; INLINE_CELLS]>| {
                while *cursor < named.len() && named[*cursor].1.row <= row {
                    let area = named[*cursor].1;
                    if area.row_end() > row {
                        open.push(area);
                    }
                    *cursor += 1;
                }
            };
        let (mut row, mut column) = (0_usize, 0_usize);
        advance_named(row, &mut named_cursor, &mut open);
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
                    advance_named(row, &mut named_cursor, &mut open);
                    continue;
                }
                let candidate = within_limit(Area {
                    column,
                    row,
                    columns: span_columns,
                    rows: span_rows,
                })?;
                let candidate_end = candidate.row_end();
                let blocking = open
                    .iter()
                    .find(|area| area.overlaps(&candidate))
                    .or_else(|| {
                        (span_rows > 1)
                            .then(|| {
                                named[named_cursor..]
                                    .iter()
                                    .map(|(_, area)| area)
                                    .take_while(|area| area.row < candidate_end)
                                    .find(|area| area.overlaps(&candidate))
                            })
                            .flatten()
                    });
                match blocking {
                    // The blocking area ends past `column` and past `row`, since it overlaps a run
                    // starting there.
                    Some(blocking) => {
                        column = blocking.column_end();
                        lowest_end = Some(
                            lowest_end
                                .map_or(blocking.row_end(), |end| end.min(blocking.row_end())),
                        );
                    }
                    None => break candidate,
                }
            };
            column = area.column_end();
            open.push(area);
            areas[child] = Some(area);
        }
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

/// `start + along` held to the finite range: a child aligned past a cell whose finite extent is
/// near the largest finite length (an alignment of 3 in a track of `1e308`) sits at that length,
/// not at an infinity, and a NaN alignment leaves the child at `start`. The tracks are finite
/// (`RenderGrid` refuses others), so only the alignment's product can leave the range.
fn finite_coordinate(start: f64, along: f64) -> f64 {
    let coordinate = start + along;
    if coordinate.is_nan() {
        start
    } else {
        coordinate.clamp(-f64::MAX, f64::MAX)
    }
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
    kind: End,
    extent_of: &mut impl FnMut(usize, End) -> RenderResult<f64>,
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

/// Lays its children out on a grid of column and row tracks (the module documentation gives the
/// placement and sizing rules). Each child's [`GridParentData`] names its cell, spans and
/// alignment.
///
/// The line of text of the grid is the highest of its children's.
///
/// ```
/// use flui_foundation::geometry::{Offset, Size};
/// use flui_objects::{RenderColoredBox, RenderGrid, TrackSize};
/// use flui_rendering::constraints::BoxConstraints;
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::testing::{Probe, RenderTester, box_node};
///
/// let columns = [TrackSize::Flex(1.0), TrackSize::Flex(1.0)];
/// let run = RenderTester::mount(
///     box_node(Mounted::new(RenderGrid::new().with_columns(columns).with_row_gap(5.0)))
///         .child(box_node(RenderColoredBox::red(10.0, 20.0)))
///         .child(box_node(RenderColoredBox::blue(10.0, 20.0)))
///         .child(box_node(RenderColoredBox::red(10.0, 20.0)).label("third")),
/// )
/// .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
/// .run_frame();
/// assert_eq!(run.offset(run.id("third")), Offset::new(0.0, 25.0));
/// ```
#[derive(Debug, Clone, RenderConfig)]
#[keeps(RowByRow)]
pub struct RenderGrid {
    #[affects(layout)]
    columns: Rc<[TrackSize]>,
    #[affects(layout)]
    rows: Rc<[TrackSize]>,
    #[affects(layout)]
    implicit_track: TrackSize,
    #[affects(layout)]
    column_gap: f64,
    #[affects(layout)]
    row_gap: f64,
    #[affects(layout)]
    alignment: AlignmentGeometry,
    #[affects(layout)]
    text_direction: TextDirection,
    #[affects(by = behavior_change)]
    clip_behavior: Clip,
}

/// Left by a layout whose children, in their order, lie along each row and row after row, each inside
/// its cell and in one row.
#[derive(Debug)]
pub struct RowByRow;

impl RenderGrid {
    /// A grid that declares no tracks and has no gaps, whose children stand at the top start of tracks
    /// as large as their content.
    #[must_use]
    pub fn new() -> Self {
        Self {
            columns: Rc::default(),
            rows: Rc::default(),
            implicit_track: TrackSize::Intrinsic { flex: None },
            column_gap: 0.0,
            row_gap: 0.0,
            alignment: AlignmentGeometry::Directional(AlignmentDirectional::TOP_START),
            text_direction: TextDirection::Ltr,
            clip_behavior: Clip::HardEdge,
        }
    }

    /// The same grid, with `columns` declared from where the text begins.
    #[must_use]
    pub fn with_columns(mut self, columns: impl Into<Rc<[TrackSize]>>) -> Self {
        self.columns = columns.into();
        self
    }

    /// The same grid, with `rows` declared from the top.
    #[must_use]
    pub fn with_rows(mut self, rows: impl Into<Rc<[TrackSize]>>) -> Self {
        self.rows = rows.into();
        self
    }

    /// The same grid, with each track that a child adds past the declared ones sized by `track`.
    #[must_use]
    pub fn with_implicit_track(mut self, track: TrackSize) -> Self {
        self.implicit_track = track;
        self
    }

    /// The same grid, with `spacing` between a column and the next. One that is negative or not finite
    /// is none.
    #[must_use]
    pub fn with_column_gap(mut self, spacing: f64) -> Self {
        self.column_gap = gap(spacing);
        self
    }

    /// The same grid, with `spacing` between a row and the next. One that is negative or not finite is
    /// none.
    #[must_use]
    pub fn with_row_gap(mut self, spacing: f64) -> Self {
        self.row_gap = gap(spacing);
        self
    }

    /// The same grid, with a child that names no alignment of its own put in its cell by `alignment`.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: AlignmentGeometry) -> Self {
        self.alignment = alignment;
        self
    }

    /// The same grid in text of `direction`: the first column is at the right in text that is read from
    /// there.
    #[must_use]
    pub const fn with_text_direction(mut self, direction: TextDirection) -> Self {
        self.text_direction = direction;
        self
    }

    /// The same grid, cut to its box by `behavior` while a child leaves it.
    #[must_use]
    pub const fn with_clip_behavior(mut self, behavior: Clip) -> Self {
        self.clip_behavior = behavior;
        self
    }

    const fn gap_along(&self, axis: Axis) -> f64 {
        match axis {
            Axis::Horizontal => self.column_gap,
            Axis::Vertical => self.row_gap,
        }
    }

    /// The tracks along `axis`, where there are `count`: the declared ones, then implicit ones.
    fn tracks_along(&self, axis: Axis, count: usize) -> AxisTracks<'_> {
        let declared = match axis {
            Axis::Horizontal => &self.columns,
            Axis::Vertical => &self.rows,
        };
        (0..count)
            .map(|index| declared.get(index).unwrap_or(&self.implicit_track))
            .collect()
    }

    /// The extents of `tracks` along `axis` in `room`. `spans` are those of the children on that axis,
    /// and `extent_of` asks one of them for the extent of its content.
    fn extents_along(
        &self,
        axis: Axis,
        tracks: &[&TrackSize],
        room: Room,
        spans: &CellSpans,
        extent_of: &mut impl FnMut(usize, End) -> RenderResult<f64>,
    ) -> RenderResult<TrackExtents> {
        let gap = self.gap_along(axis);
        let sizes = || tracks.iter().copied();
        let limit = room.limit(axis);
        let most = match limit {
            Limit::At(most) => most,
            Limit::Open | Limit::Content(_) => f64::INFINITY,
        };
        let available = tracks::room(tracks.len(), gap, most);
        let mut content = |end| content_extents(tracks, gap, available, spans, end, extent_of);
        let extents = if let Limit::Content(end) = limit {
            let content = content(end)?;
            tracks::unbounded_extents(sizes(), end, |track, _| Ok(content[track]))?
        } else {
            let (least, ideal) = (content(End::Least)?, content(End::Most)?);
            let of_content = |track: usize, end| match end {
                End::Least => Ok(least[track]),
                End::Most => Ok(ideal[track]),
            };
            tracks::resolve(sizes(), gap, room.least(axis), most, of_content)?
        };
        if span_extent(&extents, 0, extents.len(), gap).is_finite() {
            Ok(extents)
        } else {
            Err(RenderError::contract_violation(
                "RenderGrid",
                "its tracks and gaps sum past the largest finite length",
            ))
        }
    }
}

impl Default for RenderGrid {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a child aligned so stays inside a cell it fits.
fn stays_inside(alignment: Alignment) -> bool {
    [alignment.x, alignment.y]
        .iter()
        .all(|along| (-1.0..=1.0).contains(along))
}

impl Render for RenderGrid {
    type Children = Many<BoxProtocol, GridParentData, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip(|shown| clip_to_box(shown.size, shown.node.clip_behavior, shown.overflows()))
        .line(|_, _| Line::Highest)
        .in_runs(|shown| {
            shown.kept().map(|RowByRow| Runs {
                along: Axis::Horizontal,
                children_from_far: shown.node.text_direction.is_rtl(),
                runs_from_far: false,
            })
        })
        .holds_children()
        .inspect(|shown, out| {
            out.field("has_visual_overflow", &shown.overflows());
        });
}

impl BoxLayout for RenderGrid {
    fn layout(
        &self,
        room: Room,
        children: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let specs: SmallVec<[GridParentData; INLINE_CELLS]> = (0..children.len())
            .filter_map(|child| children.peek(child))
            .map(|child| child.data())
            .collect();
        let placement = place(&specs, self.columns.len(), self.rows.len())?;
        let columns = self.tracks_along(Axis::Horizontal, placement.columns);
        let rows = self.tracks_along(Axis::Vertical, placement.rows);
        let has_no_end = |axis, tracks: &[&TrackSize]| {
            room.limit(axis) == Limit::Open && tracks.iter().any(|track| track.flexes())
        };
        // A question about the content has no room to share either, and leaves such a track empty.
        if !room.is_content()
            && (has_no_end(Axis::Horizontal, &columns) || has_no_end(Axis::Vertical, &rows))
        {
            return Err(RenderError::unbounded_constraint("RenderGrid"));
        }

        let areas = &placement.areas;
        let ask = |child: usize, room: Room| match children.peek(child) {
            Some(child) => child.ask(room),
            None => Ok(Size::ZERO),
        };
        let widths = self.extents_along(
            Axis::Horizontal,
            &columns,
            room,
            &areas
                .iter()
                .map(|area| (area.column, area.columns))
                .collect(),
            &mut |child, end| Ok(ask(child, Room::OPEN.asking(Axis::Horizontal, end))?.width),
        )?;
        let width_of =
            |area: Area| span_extent(&widths, area.column, area.columns, self.column_gap);
        let width = span_extent(&widths, 0, widths.len(), self.column_gap);
        if room.asks(Axis::Horizontal).is_some() && room.asks(Axis::Vertical).is_none() {
            return Ok(room.clamp(Size::new(width, 0.0)));
        }
        let heights = self.extents_along(
            Axis::Vertical,
            &rows,
            room,
            &areas.iter().map(|area| (area.row, area.rows)).collect(),
            &mut |child, end| {
                let width = width_of(areas[child]);
                let across = Room::OPEN.give(Axis::Horizontal, width..=width);
                Ok(ask(child, across.asking(Axis::Vertical, end))?.height)
            },
        )?;
        let height = span_extent(&heights, 0, heights.len(), self.row_gap);
        let size = room.clamp(Size::new(width, height));

        let lefts = starts(&widths, self.column_gap);
        let tops = starts(&heights, self.row_gap);
        let mut lies_row_by_row = true;
        let mut before = None;
        for ((child, spec), &area) in children.zip(&specs).zip(areas) {
            let cell = Size::new(
                width_of(area),
                span_extent(&heights, area.row, area.rows, self.row_gap),
            );
            let left = match self.text_direction {
                TextDirection::Ltr => lefts[area.column],
                TextDirection::Rtl => size.width - lefts[area.column] - cell.width,
            };
            let alignment = spec.alignment.unwrap_or(self.alignment);
            let alignment = alignment.resolve(self.text_direction);
            let at = (area.row, area.column);
            child.overlay(Room::tight(cell).loosen(), |taken| {
                // The size of a child whose layout failed is its last one, which was for another cell.
                let fits = taken.width <= cell.width && taken.height <= cell.height;
                lies_row_by_row &=
                    area.rows == 1 && fits && stays_inside(alignment) && before < Some(at);
                let free = Size::new(cell.width - taken.width, cell.height - taken.height);
                let along = alignment.along_size(free);
                Offset::new(
                    finite_coordinate(left, along.dx),
                    finite_coordinate(tops[area.row], along.dy),
                )
            })?;
            before = Some(at);
        }
        if lies_row_by_row {
            cx.keep(RowByRow);
        }
        Ok(size)
    }
}

impl Inspect for RenderGrid {
    fn kind(&self) -> &'static str {
        "RenderGrid"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("columns", &self.columns.len());
        out.field("rows", &self.rows.len());
        // `TrackSize` is a recursive enum (`Max`/`Min` box two more) with no single typed
        // value, so the track lists and the implicit track are `Debug` fields.
        for (name, tracks) in [("column_tracks", &self.columns), ("row_tracks", &self.rows)] {
            #[expect(
                deprecated,
                reason = "TrackSize carries fractions and nested sizes, with no single typed value"
            )]
            out.value(name, Value::Debug(DebugField::new(tracks)));
        }
        #[expect(
            deprecated,
            reason = "TrackSize carries fractions and nested sizes, with no single typed value"
        )]
        out.value(
            "implicit_track",
            Value::Debug(DebugField::new(&self.implicit_track)),
        );
        out.field("column_gap", &self.column_gap)
            .unit(Unit::LogicalPx);
        out.field("row_gap", &self.row_gap).unit(Unit::LogicalPx);
        match self.alignment {
            AlignmentGeometry::Absolute(alignment) => {
                out.field("alignment", &alignment).unit(Unit::Fraction);
            }
            AlignmentGeometry::Directional(alignment) => {
                // Reported in the normalized coordinates of an `Alignment`, `x` standing for
                // the start component, as `GridParentData` reports its own.
                out.field(
                    "alignment_directional",
                    &Alignment::new(alignment.start, alignment.y),
                )
                .unit(Unit::Fraction);
            }
        }
        out.field("text_direction", &self.text_direction);
        out.field("clip_behavior", &self.clip_behavior);
    }
}
