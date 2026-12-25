# ADR-0538: A table's rows are lazy children of its page, and its columns share one measured content

- **Status:** Proposed (2026-12-25)
- **Date:** 2026-12-25
- **Related:** [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) §8 (rows are built between
  the layout passes of the frame that shows them),
  [ADR-0055](ADR-0055-table-rows-carry-identity.md) (a table row carries a key, which this record
  keeps),
  [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) (a focusable list is one Tab
  stop and pins its row, which §6 uses),
  [ADR-0417](ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md) (what
  the shown row does when rows are inserted above it),
  [ADR-0453](ADR-0453-lazy-children-are-requested-by-a-typed-key.md) (the request for a lazy child;
  §1 uses its index form and adds no key type),
  [ADR-0537](https://github.com/vanyastaff/flui/pull/4580) (the cost of removing rows that were
  mounted; this record removes the rows instead)
- **Sources:** `flutter/flutter@fd84ba6d` (3.50.4), `flutter/packages@61a1f4f4`,
  [CSS 2.2 §17.5.2](https://www.w3.org/TR/CSS22/tables.html#width-layout),
  [AG Grid, column sizing](https://www.ag-grid.com/javascript-data-grid/column-sizing/), all read on
  2026-12-25

## Context and problem statement

`DataTable` takes every row as a value and lays it out with `RenderTable`, one box that holds every
cell (`packages/flui-material/src/data_table.rs:299-320`,
`crates/flui-widgets/src/layout/table.rs:230-248`). A page that shows a table is then a scroll view
over a box as tall as the data, and every interaction costs the rows nobody sees. A page can already
be written with lazy rows from `CustomScrollView` and `SliverFixedExtentList`, but that page has no
table: no columns whose widths agree between rows, no header, no table semantics.

The perf dashboard (`tests/fixtures/acceptance_app/dashboard.rs`, window 1280×800), with its rows as
real children and with the same rows as lazy children of the page's viewport. Prototype at
`35633459a`, release, headless, without a GPU, medians of five interleaved runs, on one machine. The
time is the longest frame of the interaction, build to the end of paint:

| Interaction | 300 rows | 1 000 rows | 3 000 rows | Lazy, at any of the three |
|---|---|---|---|---|
| Open the page of messages | 19.8 ms | 70.2 ms | 202 ms | 2.7 to 3.1 ms |
| Return to the table | 20.4 ms | 45.8 ms | 148 ms | 2.2 to 3.1 ms |
| A filter hides a quarter of the rows | 3.5 ms | 10.0 ms | 26.1 ms | 0.8 ms |
| A search hides every row and shows it again | 20.4 ms | 58.3 ms | 165 ms | 1.7 to 1.9 ms |
| Sixty steps of the wheel, 72 px each | 0.5 ms | 1.1 ms | 1.5 ms | 0.8 to 1.2 ms |

Scrolling is the price: over the whole gesture at 300 rows the frames sum to 39 ms lazy and 23 ms
with the rows mounted, since rows are built on the way. No single frame passes 1.2 ms.

What stops a lazy table from being the table is its columns. A column as wide as its content has to
know cells that no frame has built. What others do:

| Who | Width of a column in a long table |
|---|---|
| Flutter `DataTable` | every cell is measured, then laid out; the documentation calls it expensive for much data and sends the reader to other widgets (`packages/flutter/lib/src/material/data_table.dart:396-409`) |
| Flutter `TableView` | lazy on both axes; an extent is fixed, a fraction, the remainder or a combination of those, and none reads content (`packages/two_dimensional_scrollables/lib/src/table_view/table_span.dart:35-77`) |
| CSS `table-layout: fixed` | the column elements and the first row decide; "Cells in subsequent rows do not affect column widths" |
| AG Grid | auto-size considers "the virtually rendered rows only", so its continuous mode changes widths while the user scrolls |

The question: how does a table of any length cost what its window shows, while its columns fit their
content, agree between rows from the first frame and do not move under the reader?

## Decision drivers

- **Every interaction costs the window, not the data:** mounting, layout, text, filter, sort and
  removal.
- **One mechanism of laziness.** Rows are children of the slivers `flui-view` has; this record adds
  no request, no host and no key type (ADR-0453).
- **Columns agree in every painted frame.** A row and the header never disagree by a frame.
- **Columns do not move while the reader scrolls, sorts or filters.**
- **One rule for widths.** `TrackSize` and `tracks::resolve` decide a column of a `Table`, a `Grid`
  and a lazy table alike.
- **A resize rebuilds nothing.** Widths follow the window in layout.
- **What a row holds outside the window is written down,** since an evicted row loses its state.
- **The table keeps its true size for a reader that cannot see it:** the row count and the row
  numbers are the data's.

## Considered options

For the rows:

1. A sliver of lazy rows among the page's slivers, beside the box for a table that is content.
2. `DataTable` becomes a scroll view of its own, as `ListView` is.
3. The box stays, and a box under a scroll view learns which part of it is visible.
4. A two-axis viewport of lazy cells.

For the width of a column that follows its content:

5. The header and a sample of the rows are measured, and the widths only grow.
6. Every cell of the data is measured without being mounted.
7. The rows on screen are measured as they come.
8. No content width: a column is fixed, a fraction or a share.

For how the rows learn the widths:

9. Every row resolves the same tracks against the width it is given and one shared record of content
   widths.
10. The header resolves the widths and hands each row the result.
11. The table builds its rows again when a width changes.

## Decision

Chosen options: 1, with 5 and 9.

### §1 A long table is a sliver, and its rows are the children of a lazy list

```rust
// crates/flui-widgets/src/scroll/sliver_table.rs

/// A table whose rows are built as the page's viewport reaches them.
pub struct SliverTable { /* private */ }

impl SliverTable {
    /// `row_count` rows under `columns`; `row` answers `None` past the end of the data.
    pub fn new(
        columns: impl IntoIterator<Item = TrackSize>,
        row_count: usize,
        row: impl Fn(usize) -> Option<TableRow> + 'static,
    ) -> Self;
    /// The header row, which stays at the leading edge while a row of the table shows.
    pub fn header(self, row: TableRow) -> Self;
    pub fn row_extent(self, extent: RowExtent) -> Self;
    pub fn sample(self, rows: Range<usize>) -> Self;
    pub fn find_index_by_key(self, find: impl Fn(&dyn ViewKey) -> Option<usize> + 'static) -> Self;
    pub fn focusable(self, focusable: bool) -> Self;
    pub fn controller(self, controller: SliverTableController) -> Self;
    pub fn semantics_label(self, label: impl Into<Arc<str>>) -> Self;
}

#[non_exhaustive]
pub enum RowExtent {
    /// Every row is this tall.
    Fixed(f64),
    /// Each row is as tall as its tallest cell; unbuilt rows count as `estimate`.
    Content { estimate: f64 },
}
```

It composes what exists: a `SliverMainAxisGroup` of a `PinnedHeaderSliver` and a
`SliverFixedExtentList` or a `SliverList`. One child of the list is one `Table` of one row, so a
row keeps `RenderTable`'s alignment, baseline, border and direction. The application builds a row by
its index, and a row that carries a key keeps its state while it stays in the band (ADR-0052).

A page with a metric card above the table is a `CustomScrollView` whose slivers are the card and the
table: the table does not scroll inside the page, the page scrolls. The builder is called for a row
that enters the band and, after the table's view is rebuilt, for the rows in the band.

`flui-material` gets `SliverDataTable`, which has `DataTable`'s columns, theme and selection over
`SliverTable`, with `RowExtent::Fixed(48.0)` as `DataTable`'s default height. `DataTable` stays for a
table that is content: a handful of rows inside a card, sized by all of them. Its documentation
opens with which of the two to take, and building a `DataTable` of more than 100 rows logs one
warning per creation site that names `SliverDataTable`.

### §2 A content column is as wide as the header and a sample of the rows

`TrackSize::Intrinsic` in a `SliverTable` asks the header's cell and the cells of `sample`, by
default the rows `0..16`. A table whose columns all have another size builds no sample.

- The sample's rows are built once more, under an `Offstage` beside the header: laid out, never
  painted, hit or announced. They are apart from the band because a sample row may lie outside it.
- **A width only grows** while the columns stay the same. A filter or a sort that changes the sample
  can widen a column and never narrows one, so columns do not jump back and forth between two
  sorts. New `columns` start again from nothing.
- **A later row that is wider does not widen its column.** Its cell is laid out at the column's
  width, and its text takes the overflow the cell gives it; `SliverDataTable` gives its cells an
  ellipsis. An application that knows its widest row names it: `sample(longest..longest + 1)`.

### §3 Every row resolves the same tracks against one shared record

```rust
// crates/flui-objects/src/layout/column_content.rs

/// The widths of the widest content met in each column of a group of tables.
pub struct ColumnContent { /* per column the minimum and the maximum intrinsic width, and the
                              tables that lay out by them; private */ }

// RenderTable
pub enum ColumnMeasure {
    /// The widest of this table's own cells: what a `Table` does today.
    Own,
    /// This table's cells widen the shared record, and it lays out by the record.
    Contributes(Rc<ColumnContent>),
    /// The table lays out by the record and asks none of its cells.
    Follows(Rc<ColumnContent>),
}
```

The header and the sample contribute; the rows follow. `tracks::resolve` is a function of the track
sizes, the width given and the content widths. The rows of one sliver are given one width, so equal
inputs give equal columns and no row is told a result. Then:

- **A resize** lays the rows of the band out at the new width and rebuilds nothing.
- **A following row measures no cell,** so a row that scrolls in costs its layout alone.
- **The first frame is right.** The header is the group's first child and is laid out before the
  list, whose rows are built after that pass.
- **A record that grows later** (the header's text changes, a filter changes the sample) marks the
  rows that follow it for layout, through the `LocalRenderInvalidationHandle` each took when it was
  attached. The mark is made after the contributing table has its widths and with no borrow of the
  record held. The next layout pass drains it, and a frame runs one after its last build and before
  it paints (`crates/flui-view/src/owner/layout_builder.rs`, `settle_layout_with_builders`, then
  `PipelineCell::run_frame`), so the frame that grew the record paints rows laid out by it.
- **It settles.** A width grows to the largest of a finite set of measured cells, and a following
  row never writes, so a pass that marks rows is followed by one that marks none.
- **A row that leaves** withdraws its handle in `detach`. The record holds the rows of the band and
  nothing for the data. A contributing table that unwinds in a cell's measurement has written only
  widths it measured, and marks nobody; the pass that follows its recovery does.

A measured width that is not finite is a contract violation, as a column sum is today
(`crates/flui-objects/src/layout/table.rs`, `compute_column_widths`), and is not written.

### §4 A row is as tall as the table says, or as its content

With `RowExtent::Fixed` a row's place is a multiplication, for any number of rows. With
`RowExtent::Content` the list keeps the extents it measured and an estimate for the rest, and keeps
the shown row still when an estimate turns out wrong or a row is inserted above it (ADR-0417). An
extent that is not finite and positive panics in the constructor, as in `SliverFixedExtentList`.

### §5 The table goes to a row by its index

`SliverTableController::reveal(row, alignment)` scrolls the enclosing scroll view so that the row
sits below the header. It answers `Revealed`, or a typed refusal: no table holds the controller, the
index is past the count, the page is being built. With `Fixed` rows one jump lands on the row. With
`Content` rows the jump goes to the estimated place and the pass that measures the row corrects it.
`list_focus` already goes to an unbuilt row for the arrow keys
(`crates/flui-widgets/src/scroll/list_focus.rs`, `reach_row`); the controller calls that one, and
the row offset it computes moves there.

Search over the data is the application's: it finds the index in its own data and reveals it. FLUI
has no find-in-page, and a later one that reads the mounted tree would miss unbuilt rows of every
lazy list, this one included.

### §6 What a row outside the window keeps

| What | Where it lives | Outside the band |
|---|---|---|
| Focus | the row, under `focusable(true)`: one Tab stop, arrows between rows (`FocusableSliver`) | kept: the focused row is pinned and announced (ADR-0265) |
| Selection of rows | the application's data, read by the row builder | kept |
| A half-written editor, an expanded cell | the row's state, under a `KeepAliveHandle` the cell takes | kept while the cell holds it |
| Any other state of a row | the row | lost: hover, a ripple, an animation |
| Selected text (`SelectionArea`) | the paragraphs | only text of built rows is selected and copied |

The header checkbox of `SliverDataTable` cannot read every row. The application states it,
`selection(RowSelection::{None, Some, All})`, and answers `on_select_all`; without a handler the
checkbox is not shown. `DataTable` keeps deriving both from its rows.

### §7 Assistive technology is told the table, not the band

The table is one node of role `Table` with `TableShape::new(Known(row_count + 1), Known(columns))`,
the header counted. A header cell is a `ColumnHeader`. Every cell carries its `CellPosition` in the
data, so a reader on the row 4 000 hears 4 001. `TableShape` and `CellPosition` are documented for
this case (`crates/flui-semantics/src/collection.rs:62-140`) and no table sets them today;
`SliverTable` does. A row outside the band is not in the tree: a reader reaches it by scrolling the
page's node or by the arrow keys of §6.

### Consequences

- Good, because a page with a table costs its window: at 3 000 rows the longest frame of a page
  switch goes from 202 to about 3 ms, and at 300 rows from 20 to about 3.
- Good, because the columns cost little: with content columns the same page returned in 2.3 ms at 300
  rows and 3.4 ms at 3 000, and with fixed ones in 2.3 and 2.6. The measured rows were four texts
  each, without the avatar and the bar of the fixed ones, so the pair bounds the cost and does not
  rank the two.
- Good, because removing rows (ADR-0537) and shaping their text stop being costs of a long table.
- Bad, because a wide cell past the sample is cut. The application that minds names its widest row.
- Bad, because scrolling builds rows: more work in total, inside 1.2 ms a frame in the scenario.
- Bad, because an application chooses between two tables. The box cannot be the lazy one: the
  constraints of a box do not say which part of it the viewport shows (option 3).
- Bad, because selected text ends at the band.
- Neutral, because a comparison that asks for mounted rows, as gui-bench's `app` scenario does
  ("real, non-virtualized rows"), measures the box and is not changed by this record.

### Confirmation

- The compiler: a `Follows` table has no path that writes the record (`ColumnMeasure`), and
  `RowExtent` is the one place a height is stated.
- `flui-objects`' harness gets rows for both new forms of `RenderTable`, and
  `following_tables_line_up_with_the_contributing_one`,
  `a_growing_record_lays_its_followers_out_in_the_same_frame`,
  `a_detached_follower_leaves_the_record`, and
  `a_follower_asks_none_of_its_cells_for_an_intrinsic_width`.
- `flui-widgets`: `columns_agree_in_the_first_frame_and_after_a_scroll`,
  `a_sort_never_narrows_a_column`, `a_table_without_content_columns_builds_no_sample`,
  `the_sample_is_neither_painted_hit_nor_announced`, `a_resize_builds_no_row`,
  `reveal_puts_an_unbuilt_row_below_the_header`, `a_focused_row_outlives_the_band`,
  `a_cell_announces_its_row_in_the_data`.
- The perf scenarios `lazy_table_filter`, `lazy_table_returns` and `lazy_table_scroll` at 300, 1 000
  and 3 000 rows: `Baselines::hold_scaling` holds the elements built, mounted and laid out equal at
  the three sizes.

## Pros and cons of the options

### 1. A sliver of lazy rows among the page's slivers

- Good, because it uses the lazy lists as they are, and the page scrolls as one.
- Good, because the header sticks through a sliver that exists.
- Bad, because the page is written with slivers, and the box and the sliver are two widgets.

### 2. `DataTable` becomes a scroll view of its own

- Good, because one name serves both, and moving to it is a change of constructor.
- Bad, because under a page's scroll view, the common case, it has no height to fill: it builds every
  row or becomes a scroller inside a scroller.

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

### 5. The header and a sample are measured, and the widths only grow

- Good, because the cost is the sample's, whatever the data.
- Good, because the columns are settled in the first frame and stay.
- Bad, because a wider row past the sample is cut, and a narrower sample after a filter leaves room.

### 6. Every cell of the data is measured without being mounted

- Good, because the widths are exact.
- Bad, because it is the work this record removes: text is about 42 % of the frame that mounts 3 000
  rows (measured in the change ADR-0537 describes), and every edit of the data repeats it for the
  rows it touches.

### 7. The rows on screen are measured as they come

- Good, because no row is built apart from the band.
- Bad, because a column widens under the reader as they scroll, and the widths depend on where they
  have been.

### 8. No content width

- Good, because the widths need nothing but the window.
- Bad, because each table then carries widths guessed by hand, which a translation or a larger text
  size breaks. It remains available: a table whose columns have no `Intrinsic` measures nothing.

### 9. Every row resolves the same tracks against one shared record

- Good, because a width is computed where it is used, and only content widths are shared.
- Bad, because `tracks::resolve` runs once per row, over a handful of columns.

### 10. The header resolves the widths and hands each row the result

- Good, because the tracks are resolved once.
- Bad, because the result is a copy of state that depends on the window: a resize would have to reach
  the rows through a mark even when no content changed, and a header scrolled out of the group's
  layout would leave them the last one.

### 11. The table builds its rows again when a width changes

- Good, because it needs no record in the render tree.
- Bad, because a resize rebuilds the band in every frame, and the build follows the layout it came
  from.

## More information

The prototype is the branch `claude/project-thread-elz35p-lazy-table-wip`: the lazy page
(`WIP_ROWS=1`), the page with content columns (`WIP_ROWS=content`), and `wip_columns_line_up`, which
read every amount of the band at one left edge in the first settled frame and after two scrolls. The
prototype did not test a record that grows after rows are laid out; the first test of §3's kind under
"Confirmation" does.

Revisit when a two-axis viewport is on `main` and a table widget is wanted over it, or when an
application needs exact widths for data it cannot sample.
