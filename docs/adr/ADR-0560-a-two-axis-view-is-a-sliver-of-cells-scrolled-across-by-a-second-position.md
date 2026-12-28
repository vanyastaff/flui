# ADR-0560: A two-axis view is a sliver of cells, scrolled across by a second position

- **Status:** Proposed (2026-12-28)
- **Date:** 2026-12-28
- **Related:** [ADR-0453](ADR-0453-lazy-children-are-requested-by-a-typed-key.md) §1, §3, §4, §10
  (the cell key, its region and its host, and the four questions it leaves to this record),
  [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  §3 (the kinds of children), [ADR-0538](ADR-0538-a-tables-rows-are-lazy-children-of-its-page-and-its-columns-share-one-measured-content.md)
  (a table whose rows are lazy and whose columns are all built),
  [ADR-0168](ADR-0168-descendant-reveal-through-scroll-ancestors.md) (a reveal walks the scroll
  ancestors), [ADR-0206](ADR-0206-typed-semantics-attributes.md) (the table
  shape and the place of a cell), [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md)
  (a pinned child stays built)
- **Sources:** `flutter/flutter@fd84ba6d` (3.50.4),
  `packages/flutter/lib/src/widgets/two_dimensional_viewport.dart`, and the Flutter issues named below

## Context and problem statement

ADR-0453 gave lazy children a typed key and landed the cell forms (`CellIndex`, `CellRegion`,
`AxisRuns`, `LazySlot::Cell`) without a render object that uses them. It leaves four questions: what
a table lays out for a cell with no child, what it publishes from a cell's key, the form of the
viewport, and how a box that builds on demand is written once render objects are configurations
(ADR-0521), whose kind `Lazy` is a sliver's alone.

Flutter answers with a second viewport beside the sliver one. `RenderTwoDimensionalViewport` is a box
that repeats what its viewport already does: two offsets, the cache extent, the clip, the reveal
(`:1097-1275`), kept-alive children, and it leaves the layout to a subclass. What its trackers
record of that:

| Issue | What happens |
|---|---|
| [#133170](https://github.com/flutter/flutter/issues/133170) | a table that is a part of a page, below a card, is an open request: a viewport cannot be a sliver |
| [#181169](https://github.com/flutter/flutter/issues/181169) | selecting text into a table inside a `CustomScrollView` asserts |
| [#149907](https://github.com/flutter/flutter/issues/149907) | the box's own overflow flag compares an `Offset` with a `Size`, so it always clips |
| [#157350](https://github.com/flutter/flutter/issues/157350) | the box's own cache is built in one scroll direction only |
| [#186876](https://github.com/flutter/flutter/issues/186876) | hits walk the child map in map order (`:976-998`), so a trailing pinned column loses them |

The question: which render object lays cells out along two axes, so that a page may hold it, and
which of the existing scrolling machinery does it use?

## Decision drivers

- **One mechanism.** One viewport, one demand, one host, one reveal and one correction rule, which the
  slivers already have.
- **A table is a part of a page.** What stands above and below it scrolls with it.
- **Cost by the window.** The work of a layout, a paint and a hit follows the cells in the window and
  the pinned ones in view, and not the table: 20,000 by 200 cells scrolled to the end cost what
  2,000 by 20 cost.
- **Columns of different widths.** A sheet whose columns are all equal is the rare one.
- **No kind of render object with one member** in ADR-0521.
- **A reader that cannot see the table hears its true size.**

## Considered options

For the form:

1. A sliver of cells: the page's viewport scrolls the rows, and the sliver scrolls the columns by a
   position it is lent.
2. A box that is a viewport of its own, as in Flutter, with a kind of its own in ADR-0521.
3. `SliverTable` with one horizontally scrolled, lazy list of cells in each row.

For what places the cells:

4. Two values, one for each axis: a count, extents and pinned runs.
5. A layout policy an application implements, given the window and asked for the children.

For a cell with no child:

6. A hole: the room stays and nothing is in it.
7. The row or the table ends there.

## Decision

Chosen options: 1, with 4 and 6.

### §1 The render object is a sliver, and one axis of it is the page's

```rust
// crates/flui-objects/src/sliver/cells.rs
pub struct RenderSliverCells {
    rows: CellAxis,
    columns: CellAxis,
    /// How far the columns are scrolled.
    across: ScrollPosition,
    demand: LazyDemand<CellIndex>,
    /* private */
}
```

The rows run along the main axis of the viewport. The sliver answers a scroll extent as tall as its
rows, so the viewport scrolls, clips, caches and corrects them as it does a list's, and an app bar, a
card or a second table is another sliver of the same page. The columns run across. `across` is the
position of a second scrollable (§5), which the sliver reads in its layout and to which it reports
the width of its columns and its own width, by the proposal a viewport makes (ADR-0181).

The sliver implements `LazyRender<Key = CellIndex>` and is served by the host of ADR-0453 §3. Its
region is a `CellRegion`: on each axis the run of the window widened by the cache extent on both
sides, whichever way the view last scrolled, with the pinned runs. The cache extent across is that of
the viewport.

**In the form of ADR-0521** the object is a `SliverLayout` whose kind of children is `Lazy`, given a
third parameter, the key: `Lazy<K, E, D>`, `usize` for the lists and `CellIndex` here. `Rows` becomes
`Asked<K>`, and `keep` takes `K::Region` in place of a band and an index. No box builds children on
demand, so `InBox` keeps refusing `Lazy`, and the compile-fail case of ADR-0521 stands. Until
`SliverLayout` is on `main`, the object is a `RenderSliver` over `demand_pass` and `retain`.

### §2 An axis is a value

```rust
#[derive(Clone, Debug)]
pub struct CellAxis { /* private */ }

impl CellAxis {
    /// `count` tracks of `extent`.
    pub fn uniform(count: usize, extent: f64) -> Self;
    /// `count` tracks, each as long as `extents` answers.
    pub fn varied(count: usize, extents: Rc<dyn ItemExtentDelegate>) -> Self;
    /// The first `tracks` stay at the leading edge.
    pub fn pinned_leading(self, tracks: usize) -> Self;
    /// The last `tracks` stay at the trailing edge.
    pub fn pinned_trailing(self, tracks: usize) -> Self;
}
```

A region is a product of runs (ADR-0453 §1), so a layout that places cells otherwise could not state
what it keeps: an open policy would promise what the demand cannot hold. The two axes are the whole
policy, and both directions use one text.

- **A uniform axis** finds its window by division and holds nothing per track.
- **A varied axis** keeps the offset index of `RenderSliverVariedExtentList`: one `Virtualizer`, asked by
  ordinal (ADR-0453 §7), with that list's bound on the extents one layout asks for and its estimate
  for the rest.
- **An extent that is not finite or is negative** fails the layout with the typed error of that list. No
  constructor panics.
- **A cell is laid out tight** to its row and its column. A track sized by its content is what
  `SliverTable` is for, whose columns are all built.
- **Pinned tracks** take their extent from the window. The leading ones are placed first and the
  trailing ones in what is left; tracks past the window's end are neither built nor painted, so
  pinning a thousand rows costs a window of them. The body shows between the two.

### §3 A declined cell is a hole

`ENDS_AT_DECLINE` is `false`. Where the builder answers `None` for a cell, its track keeps its
extent, no child is laid out, nothing is painted there, a press goes through to what lies under the
sliver, and nothing is published. The demand holds the declined key while the region holds it (ADR-0453
§2 item 9), so the builder is asked once and not in each layout, as Flutter asks. The count of an
axis is a statement and a declined cell does not change it: a sheet with an empty first column is
as wide as one with a full one.

### §4 Paint order is by band, and a hit is the reverse

The cells are painted in four bands: the body, the pinned columns, the pinned rows, the corners; in
each, by row and then by column. Each band is clipped to its rectangle only when a cell of it crosses
the edge, and never with `Clip::None`. A hit asks the bands in reverse, and in a band finds the row and
the column by the two axes, so a hit costs the depth of the index and not the cells of the window.
The bands follow the axis directions, so a reversed axis swaps the sides and nothing else.

### §5 A widget owns the second position, and one contact moves both

`SliverCells` is the widget of the sliver, for a page. `TwoAxisScrollView` is a scroll view whose one
sliver it is.

- **The second scrollable** is a `ScrollOwner` across, with a scope of its own for focus and semantic
  reveals. A reveal of a cell goes through the inner scope, which moves the columns, and then the
  outer one, which moves the rows (ADR-0168). `place_in_viewport` learns the sliver: what covers a
  cell is the pinned runs before it, on the axis asked about.
- **A contact on two owners** begins, updates and ends through one entry of `scroll_owner.rs` under one
  `FirstPanic`: both begin or neither, and a panic of a listener is raised after both were told.
- **`DiagonalDrag::Free`** moves both axes, and **`Locked`**, the default, gives a contact to the axis that
  led when it left the slop. An axis whose content fits takes no part and blocks nothing.
- In a page the vertical owner is the page's. The sliver finds it as any descendant finds its
  scrollable, so a diagonal drag that starts on the cells moves the page and the columns.

### §6 What a cell publishes

`SliverCells` publishes nothing of its own by default: a map of tiles is no table. With
`semantics_label` or `as_table()` it is a `Table` whose `TableShape` counts the rows and columns of the
two axes, and the host's builder wraps each built child in a `Cell` with the `CellPosition` its key
names, counted from one. A cell of a pinned leading row is a `ColumnHeader` and one of a pinned
leading column a `RowHeader`.

No node stands between the table and its cells: a row has no render object here, and the regions a
render object publishes are flat lists (`crates/flui-semantics/src/regions.rs`), which cannot hold a
child. A platform that finds a cell through a row node gets the row's number from the cell alone.
Whether each platform's reader is content with that is measured before the change that builds this
section lands, and where one is not, the sliver keeps `as_table()` out of its API until regions nest.

### Targets

| What | Bar | Held by |
|---|---|---|
| 20,000 by 200 cells with a pinned row and column, scrolled to the end | the keys wanted, the cells built and laid out and the heap counts equal those of 2,000 by 20 under the same window | `two_axis_scroll_to_end_small`, `two_axis_scroll_to_end_large` |
| A settled frame | no allocation, no key wanted | the same scenarios |
| A scroll that brings in nothing new | no cell laid out | `a_scroll_within_the_cache_lays_no_cell_out` |
| The scan of `resident_slot` | the second buffer lands where the scan costs over 5% more instructions (ADR-0453) | `two_axis_window_fill` |

### Consequences

- Good, because a table is a part of a page, and what a viewport does is written once.
- Good, because ADR-0521 keeps seven kinds of children, one of them with a parameter.
- Good, because rows inserted above the window are corrected by the rule every sliver has (ADR-0417).
- Bad, because the two axes are not alike: overscroll, snapping and correction of the rows are the
  page's, and those of the columns the inner scrollable's. A free canvas that pans in every direction
  is `InteractiveViewer`'s work and not this one's.
- Bad, because columns cannot be corrected in the pass that measured them. A varied axis across is
  exact up to the list's limit of 10,000 tracks, and past it the width is an estimate.
- Bad, because a merged cell has no key of its own: one that begins outside the region is not built.
  Spans are left out.
- Neutral, because `SliverTable` stays: its columns are sized by their content and are all built. The
  documentation of each names the other.

### What acceptance writes

- `requirements.md` R16, `design-parity.md` W16 and `tasks.md` RC25 of the render-object-coverage
  spec: `RenderTwoAxisViewport` and `TwoAxisLayout` become `RenderSliverCells` and `CellAxis`, the
  tests `harness_two_axis_viewport_*` become `harness_sliver_cells_*`, and varied extents join the
  first change.
- ADR-0453 §10, "A box that builds on demand has no kind": it needs none.
- ADR-0521 §3: `Lazy<E, D>` takes the key as its first parameter.
- `docs/gaps.md`: one bullet for each of §1 to §6, which RC25 removes.

### Confirmation

- **flui-objects**, `tests/harness/sliver_cells.rs`: `harness_sliver_cells_builds_only_the_visible_region`,
  `harness_sliver_cells_builds_the_same_region_scrolling_either_way`,
  `harness_sliver_cells_hits_a_pinned_cell_before_the_cell_it_covers` (leading and trailing, row and
  column, each axis forward and reversed),
  `harness_sliver_cells_pushes_no_clip_when_nothing_overflows`,
  `harness_sliver_cells_never_clips_with_clip_none`, `harness_sliver_cells_leaves_a_hole_for_a_declined_cell`,
  `harness_sliver_cells_builds_no_pinned_track_past_the_window`,
  `harness_sliver_cells_refuses_an_extent_no_track_can_have`.
- **flui-view**, `tests/cell_host.rs`: two keyed cells moved onto each other are swapped, a released
  keep-alive cell leaves in the frame its release schedules, and a declined cell is asked for once.
- **flui-widgets**: the drag, contact and resize tests R16 names;
  `a_table_between_two_cards_scrolls_with_its_page`, `a_cell_the_focus_comes_to_shows_beside_the_pinned_ones`,
  `a_cell_is_announced_at_its_row_and_column`.
- **The compiler:** `InBox` refuses `Lazy`, as ADR-0521's compile-fail case holds.

## Pros and cons of the options

### 1. A sliver of cells

- Good, because the viewport, its cache, clip, correction, reveal and settling are the ones every page
  has.
- Good, because the page may hold other slivers beside it (#133170).
- Bad, because the second position belongs to a scrollable that has no viewport of its own, which the
  reveal has to learn.

### 2. A box that is a viewport

- Good, because both axes are treated alike.
- Good, because it is what a Flutter author knows.
- Bad, because it repeats the viewport, and the defects above are of what it repeats or cannot be:
  the clip, the cache, the hit order, a part of a page.
- Bad, because it needs a kind of render object with one member, and a page that holds one scrolls
  inside a scroll.

### 3. A lazy list of cells in each row

- Good, because it needs no key of two parts.
- Bad, because every row owns a scroll position, or a listener of a shared one, and a horizontal step
  lays out each row's list.
- Bad, because pinned columns and the region across are decided once a row. ADR-0453 rejected it for
  the state of a cell that moves between rows.

### 4. Two axis values

- Good, because every table they describe can be stated as a region, and a hit is two searches.
- Bad, because cells that are no product of tracks (a treemap, a hexagonal map) are not expressed.

### 5. A layout policy

- Good, because it is open.
- Bad, because the region it keeps is a product of runs anyway, so a policy off the grid builds
  children it does not show or loses ones it does.
- Bad, because a policy is code of an application inside the layout, which paint order, hits and
  pinning then have to trust.

### 6. A hole

- Good, because an empty cell is ordinary in a sheet and says nothing of its neighbours.
- Bad, because a builder that means "no more rows" has to say so through the count.

### 7. The table ends

- Good, because it is what a list does (ADR-0053 item 3).
- Bad, because the first empty cell would hide the rest of its row and every row after it.

## More information

- **Not verified:** that a scrollable without a viewport serves a reveal and a scroll bar; that each
  platform reads a cell without a row node (§6). Both are the first steps of the change that builds
  this record, before its render object.
- **Elsewhere.** CSS tables pin through sticky cells, which stay in the document, and web grids
  render pinned, windowed and pinned runs of columns, which is `AxisRuns`. A search found no lazy layout
  over two axes in Compose itself; third-party ones exist
  ([LazyMatrix](https://github.com/kishore-bot/LazyMatrix)).
- **To revisit:** spans of cells, and nested semantic regions for the rows.
