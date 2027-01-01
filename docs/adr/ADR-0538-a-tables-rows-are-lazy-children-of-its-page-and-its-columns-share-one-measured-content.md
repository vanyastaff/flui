# ADR-0538: A table's rows are lazy children of its page, and its columns share one measured content

- **Status:** Accepted (2026-12-25)
- **Date:** 2026-12-25
- **Revised:** 2026-12-29: the widths depend on the ambient overflow, which is no longer part of the text style;
  2026-12-30: a table gives what it measured to the record when its layout has ended (§3).
- **Supersedes:** [ADR-0308](ADR-0308-layout-build-fixpoint-charges-only-passes-without-progress.md) §1,
  the clause by which a pass that rebuilt nothing settles while a layout mark is pending (§3 item 3)
- **Related:** [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) §8 (rows are built between
  the layout passes of the frame that shows them),
  [ADR-0055](ADR-0055-table-rows-carry-identity.md) (a table row carries a key, which this record
  keeps),
  [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) (a focusable list is one Tab
  stop and pins its row, which §6 uses),
  [ADR-0308](ADR-0308-layout-build-fixpoint-charges-only-passes-without-progress.md) §1 (when a
  frame's fixpoint settles, which §3 here changes),
  [ADR-0417](ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md) (what
  the shown row does when rows are inserted above it),
  [ADR-0453](ADR-0453-lazy-children-are-requested-by-a-typed-key.md) (Proposed: how a lazy child is
  requested; this record builds on the index form of `main` and holds with either),
  [ADR-0541](ADR-0541-a-removed-element-is-disposed-in-the-build-and-its-memory-is-freed-after-the-frame.md) (the cost of removing rows that were
  mounted)
- **Sources:** `flutter/flutter@fd84ba6d` (3.50.4), `flutter/packages@61a1f4f4`, Flutter issues
  [#134616](https://github.com/flutter/flutter/issues/134616),
  [#133170](https://github.com/flutter/flutter/issues/133170) and
  [#181169](https://github.com/flutter/flutter/issues/181169),
  [CSS 2.2 §17.5.2](https://www.w3.org/TR/CSS22/tables.html#width-layout),
  [AG Grid, column sizing](https://www.ag-grid.com/javascript-data-grid/column-sizing/), all read on
  2026-12-25

## Context and problem statement

`DataTable` takes every row as a value and lays it out with `RenderTable`, one box that holds every
cell (`crates/flui-material/src/data_table.rs:299-320`,
`crates/flui-widgets/src/layout/table.rs:230-248`). A page that shows a table is then a scroll view
over a box as tall as the data, and every interaction costs the rows nobody sees. A page can already
be written with lazy rows from `CustomScrollView` and `SliverFixedExtentList`, but that page has no
table: no columns whose widths agree between rows, no header, no table semantics.

The cost of mounting every row, on the perf dashboard (`tests/fixtures/acceptance_app/dashboard.rs`,
window 1280×800). Its orders are a `Column` of `Row`s, not a `DataTable`, which measures its cells
on top of this. Against it, the same rows as lazy children of the page's viewport. Prototype at
`35633459a`, release, headless, without a GPU, medians of five interleaved runs, one machine. The
time is the longest frame of the interaction, build to the end of paint:

| Interaction | 300 rows | 1 000 rows | 3 000 rows | Lazy, at any of the three |
|---|---|---|---|---|
| Return to the page with the table | 20.4 ms | 45.8 ms | 148 ms | 2.2 to 3.1 ms |
| A filter hides a quarter of the rows | 3.5 ms | 10.0 ms | 26.1 ms | 0.8 ms |
| A search hides every row and shows it again | 20.4 ms | 58.3 ms | 165 ms | 1.7 to 1.9 ms |
| Sixty steps of the wheel, 72 px each | 0.5 ms | 1.1 ms | 1.5 ms | 0.8 to 1.2 ms |

Leaving the table for a page of as many cards takes 202 ms at 3 000 rows and 3.1 ms when the cards
are lazy too; this record gives an application the first half of that. Scrolling is the price: over
the whole gesture at 300 rows the frames sum to 39 ms lazy and 23 ms with the rows mounted, since
rows are built on the way. No single frame passes 1.2 ms.

What stops a lazy table from being the table is its columns. A column as wide as its content has to
know cells that no frame has built. What others do, and what their trackers record:

| Who | A long table |
|---|---|
| Flutter `DataTable` | every cell is measured, then laid out; the documentation calls it expensive for much data and sends the reader to other widgets (`packages/flutter/lib/src/material/data_table.dart:396-409`) |
| Flutter `TableView` | lazy on both axes; an extent is fixed, a fraction, the remainder or a combination of those (`packages/two_dimensional_scrollables/lib/src/table_view/table_span.dart:35-77`). A column sized by its content is declined, because sizing it would build the whole table (#134616). It is a scroll view of its own: a table that is a sliver of a page is an open request (#133170), and selecting text into one inside a `CustomScrollView` asserts (#181169) |
| CSS `table-layout: fixed` | the column elements and the first row decide; "Cells in subsequent rows do not affect column widths" |
| AG Grid | auto-size considers "the virtually rendered rows only"; its continuous mode changes widths while the user scrolls |

The question: how does a table of any length cost what its window shows, while its columns fit their
content, agree between rows from the first frame and do not move under the reader?

## Decision drivers

- **Every interaction costs the window, not the data:** mounting, layout, text, filter, sort and
  removal.
- **One mechanism of laziness.** Rows are children of the slivers `flui-view` has; this record adds
  no request, no host and no key type.
- **Columns agree in every painted frame.** A row and the header never disagree by a frame.
- **Columns do not move while the reader scrolls, sorts or filters.**
- **A row is built once.** Its state, its keys, its focus and what it starts when it mounts exist
  once.
- **One rule for widths.** `TrackSize` and `tracks::resolve` decide a column of a `Table`, a `Grid`
  and a lazy table alike.
- **A resize rebuilds nothing.** Widths follow the window in layout.
- **The table keeps its true size for a reader that cannot see it:** the row count and the row
  numbers are the data's.

## Considered options

For the rows:

1. A sliver of lazy rows among the page's slivers, beside the box for a table that is content.
2. `DataTable` becomes a scroll view of its own, as `ListView` is.
3. The box stays, and a box under a scroll view learns which part of it is visible.
4. A two-axis viewport of lazy cells.

For the width of a column that follows its content:

5. The header and the first window of rows are measured, and then the widths are closed.
6. The header and a hidden second copy of some rows are measured.
7. Every cell of the data is measured without being mounted.
8. The rows on screen are measured for as long as the table lives.
9. No content width: a column is fixed, a fraction or a share.

For how the rows learn the widths:

10. Every row resolves the same tracks against the width it is given and one shared record of content
    widths.
11. The header resolves the widths and hands each row the result.
12. The table builds its rows again when a width changes.

## Decision

Chosen options: 1, with 5 and 10.

### §1 A long table is a sliver, and its rows are the children of a lazy list

```rust
// crates/flui-widgets/src/scroll/sliver_table.rs

/// A table whose rows are built as the page's viewport reaches them.
pub struct SliverTable { /* private */ }

impl SliverTable {
    /// `row_count` rows of `row_extent` under `columns`; `row` builds the row at an index below
    /// the count.
    pub fn new(
        columns: impl IntoIterator<Item = TrackSize>,
        row_extent: RowExtent,
        row_count: usize,
        row: impl Fn(usize) -> TableRow + 'static,
    ) -> Self;
    /// The header row, which stays at the leading edge while a row of the table shows.
    pub fn header(self, row: TableRow) -> Self;
    /// Cells measured for the content columns and never shown (§2).
    pub fn widest(self, cells: TableRow) -> Self;
    /// What the cells are styled by, or the version of the data: a new value measures again (§2).
    pub fn measured_by(self, inputs: impl PartialEq + 'static) -> Self;
    pub fn vertical_alignment(self, alignment: TableCellVerticalAlignment) -> Self;
    pub fn text_baseline(self, baseline: TextBaseline) -> Self;
    pub fn border(self, border: TableBorder) -> Self;
    pub fn find_index_by_key(self, find: impl Fn(&dyn ViewKey) -> Option<usize> + 'static) -> Self;
    pub fn focusable(self, focusable: bool) -> Self;
    pub fn controller(self, controller: SliverTableController) -> Self;
    pub fn semantics_label(self, label: impl Into<Arc<str>>) -> Self;
}

/// How tall the rows are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowExtent { /* private */ }

impl RowExtent {
    /// Every row is `extent` tall.
    pub const fn fixed(extent: f64) -> Self;
    /// Each row is as tall as its tallest cell; a row not built yet counts as `estimate`.
    pub const fn content(estimate: f64) -> Self;
}
```

It composes what exists: a `SliverMainAxisGroup` of a `PinnedHeaderSliver` and a
`SliverFixedExtentList` or a `SliverList`. One child of the list is one table of one row. A row that
carries a key keeps its state while it stays in the band (ADR-0052). A page with a card above the
table is a `CustomScrollView` whose slivers are the card and the table: the table does not scroll
inside the page, the page scrolls.

The count is a statement: the builder answers for every index below it, and data that changed its
length is a new `SliverTable` with a new count and a builder that holds the new data. A row whose
cells do not match the columns in number is squared up with the warning `Table::new` gives.

Two rules of a table of many rows are restated for tables of one:

- **A row fills the height it is given.** `RenderTable` sizes a row by its tallest cell and ignores a
  taller tight height, so a short row in a 48 px slot would paint a short decoration and align its
  cells to the top. A table of one row *that shares its columns* takes the constraint's minimum height
  as the row's. Any other table is laid out as today: a `DataTable` of a heading alone in an
  `Expanded` does not stretch it.
- **A border is the whole table's.** `SliverTable` splits its `TableBorder`. Every row draws the outer
  and the inner vertical edges. The header draws the top, and `horizontal_inside` on its bottom edge,
  so the line stays under it while it is stuck; without a header the first row draws the top. Every
  later data row draws `horizontal_inside` on its top edge, the last one the bottom, and a header over
  no rows the bottom in place of the inner line. A line between rows is drawn as an inner line
  (`RenderTable::with_rows_around`) and not as an outer side, so one of another colour
  neither cuts the outer edges nor squares their corners. The wrapper around the row builder knows
  the index and the count, and a change of either rebuilds it.

The header takes every pointer within it, so a tap beside its cells does not reach the row that has
scrolled under it.

`flui-material` gets `SliverDataTable`, which has `DataTable`'s columns, theme and selection over
`SliverTable`, with rows 48 px high. `DataTable` stays for a table that is content: a
handful of rows inside a card, sized by all of them. The documentation of each opens with which of
the two to take.

### §2 The first window of rows measures the content columns, and then they are closed

`TrackSize::Intrinsic` in a `SliverTable` is as wide as the widest of the header's cell, the cells of
`widest` and the cells of the first window of rows. A table whose columns all have another size
measures nothing, and reads nothing of what the cells are laid out by.

- **The record of widths is open** from its creation to the end of the first painted frame in which
  the rows laid out by it are together at least as tall as the viewport, or are all the rows there
  are. While it is open, every table of the group that is laid out widens it. A table that peeks in
  with one row at the bottom of a page stays open until a window of its rows was measured, and so does
  an empty one until its data arrives; their columns can still widen while the first window scrolls in.
- **Then it is closed.** A row that scrolls in, a filter or a sort measures nothing and moves no
  column. The table's state closes it from a post-frame callback, which asks for no frame (ADR-0367).
  The callback holds the record it was registered for and registers itself again while that record is
  open and the table is mounted, since rows arrive by a scroll that does not rebuild the table. A
  frame in which something in a cell of the table failed to be measured or laid out leaves the record
  open, and so does each frame after it until that is laid out or its row is dropped.
- **A later row that is wider does not widen its column.** Its cell is laid out at the column's
  width, and its text takes the overflow the cell gives it; `SliverDataTable` gives its cells an
  ellipsis. An application that knows its widest values passes them to `widest`, one cell per column,
  each from the row where it is widest. Those are views made to be measured, in a sliver of no extent
  at the head of the group, under `Offstage` and `ExcludeFocus`: laid out, not painted, hit, focused
  or announced. They are views, which nothing compares, so their coming and going starts a new record
  and other cells do not: `measured_by` names the version of the data they come from. A table that
  measures nothing builds none.
- **The record belongs to what was measured.** With a content column, the state reads the columns,
  the text scaler, the font weight adjustment, the default text style, the ambient overflow of a
  `DefaultTextLimits` (an ellipsis lowers the least width of a text), the locale and the text
  direction, and a change of any starts a new open record, which the rows of the band measure. What
  the cells carry themselves the table cannot see, so it takes it as a value:
  `measured_by(impl PartialEq + 'static)`. `SliverDataTable` passes its resolved text styles and
  spacing; an application passes the version of its data when the data becomes other data.

### §3 Every row resolves the same tracks against one shared record

```rust
// crates/flui-objects/src/layout/column_content.rs

/// The content widths of the columns a group of tables shares.
pub struct ColumnContent { /* per column the widest minimum and maximum intrinsic width, whether it
                              is open, and the tables that lay out by it; private */ }

impl ColumnContent {
    /// No later cell widens a column.
    pub fn close(&self);
}

impl RenderTable {
    /// The same table, with its columns laid out by `content`, shared with other tables, in place of its
    /// cells alone.
    pub fn with_shared_content(self, content: Option<ColumnContent>) -> Self;
}
```

`tracks::resolve` is a function of the track sizes, the width given and the content widths. The
tables of one group are given one width and one record, so they get equal columns and none is told a
result. A resize lays the rows of the band out at the new width and rebuilds nothing. Against a
closed record a row asks none of its cells for an intrinsic width, so a row that scrolls in costs its
layout alone.

While the record is open:

1. A table measures its cells into a local buffer and lays them out by the larger of it and the record.
   When its layout has ended, the buffer goes to the record (`LayoutContext::contribute`, ADR-0521 §5), column by
   column the larger of the two. A cell that answers more than 2^53, past which a pixel is not counted,
   counts as zero for every table, the measuring one included. An
   error that ends the table's layout (text still being prepared) commits nothing; any other failure
   of a cell is contained by the layout walk, which answers zero for it.
2. In the same step the commit marks every other table of the record for layout, the header included,
   if a column grew. The marks go through the `LocalRenderInvalidationHandle` each table took when it
   was attached, cloned out of the record first, with no borrow of it held.
3. **The frame's layout fixpoint runs another pass while a node is marked for layout.** A mark left
   for `PipelineCell::run_frame` would be laid out after the last build: a `LayoutBuilder` in a cell
   would paint what it built for the old width, and content rows that grew shorter would leave a gap.
   Each node gets such a pass, uncharged, once until something is built again (a new row may widen a
   column that grew before), and a node marked again before that waits for the frame's own layout. A
   charge would spend ten passes and log an error in every frame of a render object that marks itself
   while it is laid out, as an `AnimatedSize` measured twice in one pass does. ADR-0308 §1 states when
   a fixpoint settles.
4. It settles: a width is the largest of a finite set of cells, a pass that builds nothing measures
   each of them once, and a pass in which none grew marks nobody.

The record of a table is a listened value of its configuration (ADR-0521 §6): another one lays the table
out, one moved by a `GlobalKey` hears its own again, and a table that leaves the tree hears none. The
record so holds the tables of the band and nothing for the
data. The dry layout and the intrinsic queries of a table never write: they answer by the larger of
the record and, while it is open, their own cells.

### §4 A row is as tall as the table says, or as its content

With `RowExtent::fixed` a row's place is a multiplication, for any number of rows. With
`RowExtent::content` the list keeps the extents it measured and an estimate for the rest, and keeps
the shown row still when an estimate turns out wrong or a row is inserted above it (ADR-0417). An
extent that is not finite and positive fails the table's layout with a typed error, as a
`TreeRowExtent` does; no constructor panics (`docs/PANIC-POLICY.md`).

### §5 The table goes to a row by its index, and focus stays where it is

```rust
impl SliverTableController {
    pub fn reveal(&self, row: usize, alignment: RevealAlignment) -> Result<(), RevealRowError>;
}

pub enum RevealAlignment { Nearest, Leading, Center, Trailing }
```

`reveal` scrolls the enclosing scroll view so that the row sits in the part of the viewport that the
header and what is pinned before the table leave free. `RevealRowError` says why it did not: no table
holds the controller, the index is past the count, the table has not been laid out in a scroll view,
the page is being built. A controller drives one table at a time, as a `TreeSliverController` does:
the first live one given it, and the next when that one lets go.

The offset of a row is a function without focus (`scroll/row_place.rs`), which `list_focus` calls for
the arrow keys and the controller for a reveal, so that a search that reveals a match keeps the focus
of its field:

- it starts from the list's own place in the scroll view, whether or not a row of it is built;
- it reads the row's offset from the list, fixed, varied or measured;
- the controller leaves out what stays over the rows, by the walk a focus reveal takes
  (`place_in_viewport`): the header before the list in the group, and the pinned slivers before the
  table, such as an app bar. A group or a sticky list before the table takes its headers with it, so
  they are not counted (`SliverGeometry::pinned_extent`).

With fixed rows one jump lands on the row. With content rows the jump goes to an estimated place, and
after each of the next frames, eight at most, the page goes to where the rows measured by then put the
row. A page that something else scrolls in between is left to it. A scroll view around the enclosing one
is not scrolled, unlike by a focus reveal: the application that shows a table inside such a page has a
controller for each.

Search over the data is the application's: it finds the index in its own data and reveals it. FLUI
has no find-in-page, and a later one that reads the mounted tree would miss the unbuilt rows of every
lazy list.

### §6 What a row outside the band keeps

| What | Where it lives | Outside the band |
|---|---|---|
| Focus | the row, under `focusable(true)`: one Tab stop, arrows between rows (the list node of `FocusableSliver`), none for a table with no rows | kept: the focused row is pinned and announced (ADR-0265) |
| Selection of rows | the application's data, by row key, read by the row builder | kept |
| A half-written editor, an expanded cell | the row's state, under a `KeepAliveHandle` the cell takes | kept while the cell holds it |
| Any other state of a row | the row | lost: hover, a ripple, an animation |
| Selected text (`SelectionArea`) | the paragraphs | only text of built rows is selected and copied |

The header checkbox of `SliverDataTable` cannot read every row. The application states it,
`selection(RowSelection::{None, Some, All})`, and answers `on_select_all`; without a handler the
checkbox is not shown. `DataTable` keeps deriving both from its rows.

### §7 Assistive technology is told the table, not the band

The tree is a `Table`, its rows, their cells, and nothing between them:

- The `Table` node wraps the group. Its `TableShape` counts the rows of the data and the header if
  there is one, by a checked addition whose overflow is `SetSize::Unknown`.
- The header is a `Row` of `ColumnHeader`s. Each lazy child is a `Row` with its `row_index`, and each
  cell carries its `CellPosition`: the first data row is row 2 under a header and row 1 without one.
  The row's builder gives each cell its node, inside the cell's `TableCell` where it has one, since
  the table's layout reads that one's alignment: a `TableCell` that another view of the cell builds
  is not seen.
- The list declares no collection of its own. A lazy sliver declares one, role `List`, by default
  (`crates/flui-objects/src/sliver/announced_set.rs`), which would stand between the table and its
  rows; `SemanticSetMapping::none()` declares none, and only this table uses it.

`TableShape` and `CellPosition` are documented for a table that is not all built
(`crates/flui-semantics/src/collection.rs`). A row outside the band is not in the tree: a reader
reaches it by scrolling the page's node or by the arrow keys of §6.

### Consequences

- Good, because a page with a table costs its window: at 3 000 rows the longest frame of a return to
  it goes from 148 to about 3 ms, and at 300 rows from 20 to about 2.
- Good, because content columns cost little. With the first band measured, a return takes 2.1 ms at
  300 rows and 2.0 ms at 3 000, a filter 0.6 and 0.7 ms (medians of seven, prototype at `3d7f4bf46`, whose
  rows are four texts without the avatar and the bar of the table above, so the two sets of numbers
  are not compared).
- Good, because removing rows (ADR-0541) and shaping their text stop being costs of a long table.
- Bad, because a cell wider than everything in the first window is cut. The application that minds
  passes its widest values.
- Bad, because the widths depend on the rows the table first showed: a page restored at row 4 000
  measures those. A table that first shows less than a window of rows can widen its columns while
  the first window scrolls in.
- Bad, because a font that arrives after the record closed does not reopen it. The columns keep the
  widths of the fallback until one of §2's inputs changes.
- Bad, because scrolling builds rows: more work in total, inside 1.2 ms a frame in the scenario.
- Bad, because an application chooses between two tables. The box cannot be the lazy one: the
  constraints of a box do not say which part of it the viewport shows (option 3).
- Bad, because selected text ends at the band.
- Neutral, because a comparison that asks for mounted rows, as gui-bench's `app` scenario does,
  measures the box and is not changed by this record.

### Confirmation

- The compiler: a table joins a group through `with_shared_content` alone, and `RowExtent` is the one
  place a height is stated.
- `flui-objects`, over `RenderTable`s in the harness:
  `tables_of_one_record_line_up_whichever_of_them_grew_it`,
  `a_width_no_column_can_have_widens_none`,
  `a_width_no_column_can_have_leaves_the_other_rows_theirs`, `a_cell_that_fails_to_measure_widens_no_column`,
  `a_wake_that_panics_fails_no_table`, `a_table_moved_in_the_tree_joins_its_record_again`,
  `a_closed_record_asks_no_cell_for_an_intrinsic_width`, `a_dry_layout_writes_no_record`,
  `a_detached_table_leaves_the_record`, `another_record_moves_the_table_to_it` and
  `a_table_of_one_row_fills_a_tight_height_only_with_a_shared_record`.
- `flui-view`: `a_mark_made_in_the_last_pass_is_laid_out_before_the_last_build`, with a
  `LayoutBuilder` below the marked node, `a_chain_of_marks_is_laid_out_in_one_frame`,
  `a_node_asked_again_after_a_build_gets_another_pass` and
  `a_node_asked_again_gets_no_second_pass`.
- `flui-widgets`: `columns_agree_in_the_first_frame_and_after_a_scroll`,
  `while_open_a_header_cell_that_grows_moves_every_row_in_the_same_frame`,
  `a_later_wider_row_does_not_widen_its_column`, `a_sort_or_a_filter_moves_no_column`,
  `rows_that_arrive_later_are_measured`,
  `a_table_that_opens_below_the_window_closes_after_its_first_window`,
  `another_text_size_measures_the_columns_again`, `what_the_cells_are_laid_out_by_measures_them_again`,
  `a_row_is_built_once_by_a_frame_that_shows_it`, `a_tap_on_the_header_reaches_no_row_under_it`, `widest_cells_are_not_painted_hit_focused_or_announced`,
  `a_resize_builds_no_row`, `a_border_is_drawn_once_around_and_between_the_rows`,
  `reveal_puts_an_unbuilt_row_below_the_header_and_keeps_the_focus`,
  `a_row_of_an_estimated_height_reaches_its_place`, `a_reveal_gives_way_to_what_moves_the_page_next`,
  `reveal_reaches_a_table_that_grows_in_reverse`, `a_controller_drives_the_table_that_holds_it`,
  `reveal_follows_the_direction_of_the_page`, `a_row_too_tall_to_show_is_put_at_its_leading_edge`,
  `a_page_that_shows_all_its_rows_stays`,
  `reveal_reaches_a_table_below_the_window`, `reveal_clears_a_pinned_app_bar`, `each_refusal_of_reveal_is_answered`,
  `a_focused_row_outlives_the_band`, `a_row_that_holds_its_editor_outlives_the_band`,
  `the_semantics_tree_is_a_table_of_rows_of_cells`, with and without a header and
  focusable rows,
  `widest_cells_are_measured_when_they_first_appear`,
  `a_frame_that_failed_to_measure_a_cell_leaves_the_columns_open`,
  `a_keyed_row_keeps_its_state_where_the_data_moves_it` and
  `a_row_that_stays_is_announced_at_its_new_place`.
- `flui-material`: `a_cell_wider_than_its_column_ends_in_an_ellipsis` and
  `the_header_checkbox_shows_the_stated_selection_and_only_with_a_handler`.
- The perf scenarios `lazy_table_filter`, `lazy_table_returns` and `lazy_table_scroll` at 300 and
  3 000 rows, held by `Baselines::hold_scaling`, which compares the counts of the two sizes.

## Pros and cons of the options

### 1. A sliver of lazy rows among the page's slivers

- Good, because it uses the lazy lists as they are, and the page scrolls as one.
- Good, because the header sticks through a sliver that exists.
- Bad, because the page is written with slivers, and the box and the sliver are two widgets.

### 2. `DataTable` becomes a scroll view of its own

- Good, because one name serves both, and moving to it is a change of constructor.
- Bad, because under a page's scroll view, the common case, it has no height to fill: it builds every
  row or becomes a scroller inside a scroller, the shape #133170 asks to leave.

### 3. A box under a scroll view learns which part of it is visible

SwiftUI's `LazyVStack` has this shape: a stack inside a `ScrollView`.

- Good, because the page stays a `Column`, and every long column could gain by it.
- Bad, because it is a second mechanism of laziness: box constraints carry no window, so each box
  between the viewport and the table would have to pass one on, and layout would depend on the
  scroll offset through boxes that do not know it.
- Bad, because the height of a box is known before its children, and here it is an estimate that
  moves the content below it.

### 4. A two-axis viewport of lazy cells

- Good, because a table of hundreds of columns needs it; a later record may put a table widget over
  the two-axis viewport.
- Bad, because a page's table has a handful of columns, all visible, and a cell per lazy child
  multiplies the requests by the columns.
- Bad, because it scrolls by itself, with option 2's problem.

### 5. The first window is measured, and then the widths are closed

- Good, because the rows measured are the rows the reader sees, built once.
- Good, because the columns are settled in the first frame and stay.
- Bad, because a wider row past the band is cut, and which rows are measured depends on where the
  table opened.

### 6. A hidden second copy of some rows is measured

- Good, because the rows measured are the same wherever the table opens.
- Bad, because a row of the sample that is also in the band exists twice: a `GlobalKey` in it is a
  duplicate, and what it loads when it mounts is loaded twice.
- Bad, because it builds rows nobody sees, and the first frame of the prototype was no better for it.

### 7. Every cell of the data is measured without being mounted

- Good, because the widths are exact.
- Bad, because it is the work this record removes: about 40 % of the frame that mounts a page of
  3 000 rows is text (the measurements of ADR-0541's change), and every edit of the data repeats it
  for the rows it touches.

### 8. The rows on screen are measured for as long as the table lives

- Good, because no visible cell is ever cut.
- Bad, because a column widens under the reader as they scroll, and the widths depend on where they
  have been.

### 9. No content width

- Good, because the widths need nothing but the window. Flutter's `TableView` stops here.
- Bad, because each table then carries widths guessed by hand, which a translation or a larger text
  size breaks. It remains available: a table whose columns have no `Intrinsic` measures nothing.

### 10. Every row resolves the same tracks against one shared record

- Good, because a width is computed where it is used, and only content widths are shared.
- Bad, because `tracks::resolve` runs once per row, over a handful of columns.

### 11. The header resolves the widths and hands each row the result

- Good, because the tracks are resolved once.
- Bad, because the result is a copy of state that depends on the window: a resize would have to reach
  the rows through a mark even when no content changed.
- Bad, because a table without a header has nobody to resolve them.

### 12. The table builds its rows again when a width changes

- Good, because it needs no record in the render tree.
- Bad, because a resize rebuilds the band in every frame, and the build follows the layout it came
  from.

## More information

The prototype is the branch `claude/project-thread-elz35p-lazy-table-wip`: the lazy page
(`WIP_ROWS=1`), the page with content columns (`WIP_ROWS=content`), and `wip_columns_line_up`, which
read every amount of the band at one left edge once the page settled and after two scrolls. It closes
no record and does not change the fixpoint, which item 3 of §3 does with a test of its own.

Revisit when a two-axis viewport is on `main` and a table widget is wanted over it, or when an
application needs exact widths for data it cannot name the widest values of.
