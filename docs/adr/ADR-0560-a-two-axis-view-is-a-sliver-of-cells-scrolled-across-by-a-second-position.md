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

For a contact that moves both axes:

8. One recognizer of the sliver, whose step takes its own axis and leaves the rest to the nested
   scroll chain (ADR-0209).
9. A contact begun on both scroll owners.

## Decision

Chosen options: 1, with 4, 6 and 8.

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
sides, whichever way the view last scrolled, with the pinned runs. A sliver is told what is left of the
cache along the main axis and nothing of the cache across, so the extent across is a value of its own,
equal to a viewport's default (250 logical pixels) until it is set.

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
    /// A track for each of `extents`, as long as it says.
    pub fn listed(extents: impl Into<Rc<[f64]>>) -> Self;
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
- **A listed axis** adds its extents up when it is made. Its sum and the place of every track are exact
  whatever the number of tracks, no layout asks for an extent, and two lists are compared by their
  values, so a build that writes the same list lays nothing out again.
- **An extent that is not finite or is negative** fails the layout with the typed error of that list. No
  constructor panics.
- **A cell is laid out tight** to its row and its column. A track sized by its content is what
  `SliverTable` is for, whose columns are all built.
- **Pinned rows** stand in the part of the window that is the sliver's: from the offset it is scrolled
  to, past what an earlier sliver paints over it (`overlap`, as a sticky row counts it), to the end
  of the window or of the table, whichever comes first. So they stand under a pinned app bar and not
  behind it, a table shorter than its window has no gap before its last row, and in a viewport that
  shrink-wraps, where the window has no end, the trailing rows stand at the end of the table. Where
  the table leaves, its end pushes the leading rows out.
- **Pinned columns** stand at the two edges of the sliver's cross extent, or of the columns where those
  are narrower.
- The leading ones are placed first and the trailing ones in what is left; tracks past the window's
  end are neither built nor painted, so pinning a thousand rows costs a window of them. The body
  shows between the two.
- What the rows cover leaves with the table, as a sticky row leaves with its list: the reveal of a
  later sliver does not count it (`SliverGeometry::pinned_extent`).

### §3 A declined cell is a hole

`ENDS_AT_DECLINE` is `false`. Where the builder answers `None` for a cell, its track keeps its
extent, no child is laid out, nothing is painted there and nothing is published. A press there goes
through to what lies under the sliver, and never to a body cell that a pinned track covers. The
demand holds the declined key while the region holds it (ADR-0453 §2 item 9), so the builder is asked
once and not in each layout, as Flutter asks. The count of an axis is a statement and a declined cell
does not change it: a sheet with an empty first column is as wide as one with a full one.

### §4 Paint order is by band, and a hit is the reverse

The cells are painted in four bands: the body, the pinned columns, the pinned rows, the corners; in
each, by row and then by column. Each band has a rectangle, and is clipped to it only when a cell of
it crosses the edge. `clip` is a value of the sliver, as it is of a viewport, and `Clip::None` clips no
band. A hit finds the one band whose rectangle holds the point, the topmost first, and in it the row
and the column by the two axes, so it costs the depth of the index and not the cells of the window.
The bands follow the axis directions, so a reversed axis swaps the sides and nothing else.

### §5 A widget owns the second position, and a contact goes through the nested chain

`SliverCells` is the widget of the sliver, for a page. `TwoAxisScrollView` is a scroll view whose one
sliver it is.

- **Input reaches a sliver.** What a `Scrollable` puts around its viewport is boxes: the recognizers, the
  wheel claim, the hold of a moving list, the semantics. `RenderSliverCells` takes the place of the
  viewport and not of a box, so `Listener` and `GestureDetector` get a sliver form over the same
  configuration, as `Focus` and `AnchoredBox` have one, and `Scrollable` states what it wraps with one
  function per protocol in place of naming the box forms. The area that takes input is the part of
  the sliver in the window. This is built first and alone: it moves no behavior of a box scrollable.
- **One contact, one recognizer.** The sliver's `ScrollOwner` is a leaf of the page's nested chain.
  Under **`DiagonalDrag::Locked`**, the default, its recognizer is a horizontal drag beside the page's
  vertical one, and the arena gives the contact to one of them, as it does for a pager over a list.
  Under **`DiagonalDrag::Free`** it is a pan: a step takes its own axis across and offers the rest
  up the chain, where the page's scrollable takes the main axis (the chain latches each axis to its
  own consumer already). A release hands the main axis its velocity at once, beside the fling
  across, and not when that one ends. The page's vertical recognizer stays in the arena and loses
  to the pan, the deeper member, when one move takes both past their slop. For that the pan of a
  scrollable uses the slop of a drag along an axis: the free pan's own is twice as wide for a mouse
  (`DEFAULT_MOUSE_PAN_SLOP`), and a slow drag would go to the page. A connection of the application
  between the two hears one sequence, both axes of the drag, its release and the end of the run
  across; one above the page hears both runs, under one sequence id. What neither takes is the
  overscroll of the axis it is on, by that scrollable's physics.
- **An axis whose content fits** takes no part and blocks nothing.
- **A wheel or a touchpad** over the cells takes the horizontal part across and leaves the vertical part
  to the page, by the wheel claim every scrollable makes.
- **A reveal** of a cell, asked by the focus or by assistive technology, goes through the scope of the
  sliver, which moves the columns, and then the page's, which moves the rows (ADR-0168). A scroll
  ancestor hands the next one its own viewport as the target, and the sliver has none. So a scope of one
  axis cuts the target to its window on that axis alone and hands on the target's own extent on the other,
  whichever of the two asks. Otherwise a cell built below the window would never be scrolled to.
  `PlaceInViewport` holds what covers the target at each of the two ends, in place of one obstruction,
  and `unobstructed_span` insets both: a trailing row of totals covers a cell as a leading header
  does. A pinned cell is covered by nothing on the axis it is pinned on, and moves nothing there.
- **The bar across** has no place in a sliver, whose bottom edge may be below the window.
  `TwoAxisScrollView` shows it over the window's edge, with the one of the rows; a page that holds a
  `SliverCells` shows one where it chooses, over the controller it gave the sliver.

### §6 What a cell publishes

- **A scroll node across.** The sliver publishes one node. While the columns do not fit it holds the scroll
  source of the second position, its scroll actions to the two sides and the reveal, as a `Scrollable`
  does of its viewport. The rows are the page's node's. A sliver whose columns fit and that is no table
  publishes no node.
- **The clip of what is published** grows by the cache extent on both axes, so a cell that was built
  beside the window is read as one below it is.
- **A table only when it is one.** A map of tiles is no table. With `semantics_label` or `as_table()` the
  node is there whether the columns fit or not. It holds a `Table` whose `TableShape` counts the rows and
  columns of the two axes, and the host's builder wraps each built child in a `Cell` with the
  `CellPosition` its key names, counted from one. A cell of a pinned leading row is a `ColumnHeader` and
  one of a pinned leading column a `RowHeader`.

No node stands between the table and its cells: a row has no render object here, and the regions a
render object publishes are flat lists (`crates/flui-semantics/src/regions.rs`), which cannot hold a
child. A row node would not carry the row's number to a reader either. The adapters of the AccessKit
release in `Cargo.lock` give a native reader no numeric row or column of a node: none of the five
(Windows, macOS, iOS, Android, AT-SPI) reads `row_index` or `column_index`, and the Windows one passes on
their text forms alone. The web mirror writes no `aria-rowindex` and no `aria-colindex`. So the place of a cell
is published and not heard today, for `SliverTable`, which has row nodes, as well. Two things follow, both
of the hosts and for both tables:

- **On the web** the mirror writes the counts and the indices, and puts the cells of a table that have no
  row above them under a `role="row"` element for each row, since ARIA wants a cell inside a row.
- **On the others** the numbers wait for the adapters. Until then `docs/gaps.md` says that a reader hears the
  cell and not its place.

### §7 What an application writes

A sheet that fills its room is one constructor, with a value for each axis and a closure for a cell:

```rust
TwoAxisScrollView::new(
    CellAxis::uniform(orders.len() + 1, 40.0).pinned_leading(1),
    CellAxis::listed([64.0, 240.0, 120.0, 120.0]).pinned_leading(1),
    move |cell| orders.text_of(cell).map(Text::new),
)
```

It scrolls on both axes, pins the header and the first column, shows both bars and needs no controller,
no delegate and no type for a cell. Flutter's
[`TableView.builder`](https://pub.dev/documentation/two_dimensional_scrollables/latest/two_dimensional_scrollables/TableView/TableView.builder.html)
says the same with a `TableSpan` built for each row and column and a `TableViewCell` around each child.
The closure is an `F: Fn(CellIndex) -> Option<V>` with `V: IntoView`: `None` is the hole of §3, and cells of
several view types are boxed, as in a `Vec` of children. `semantics_label`, `diagonal_drag`,
`clip` and a controller for each axis are setters.

The same three arguments make a part of a page:

```rust
CustomScrollView::new((
    SliverToBoxAdapter::new().child(summary),
    SliverCells::new(rows, columns, cell),
    SliverToBoxAdapter::new().child(notes),
))
```

### Targets

| What | Bar | Held by |
|---|---|---|
| 20,000 by 200 cells with a pinned row and column, scrolled to the end | the keys wanted, the cells built and laid out and the heap counts equal those of 2,000 by 20 under the same window | `two_axis_scroll_to_end_small`, `two_axis_scroll_to_end_large` |
| A settled frame | no allocation, no key wanted | the same scenarios |
| A scroll that brings in nothing new | no cell laid out | `a_scroll_within_the_cache_lays_no_cell_out` |
| A step across with other slivers in the window | none of them runs its layout | `a_step_across_lays_out_no_other_sliver` |
| The scan of `resident_slot` | the second buffer lands where the scan costs over 5% more instructions (ADR-0453) | `two_axis_window_fill` |

The fourth row rests on the viewport. A sliver is no relayout boundary, so a step across marks the
viewport, which lays out the slivers a change reaches and serves the settled geometry of the others
(`viewport_lays_out_only_the_slivers_a_change_reaches`). A sliver that comes to rely on a layout under
equal constraints owes a mark of its own.

### Consequences

- Good, because a table is a part of a page, and what a viewport does is written once.
- Good, because ADR-0521 keeps seven kinds of children, one of them with a parameter.
- Good, because a contact needs no second sequence, and what an application's connection hears stays
  one.
- Bad, because a sliver needs forms of the listener and the detector that only boxes have.
- Bad, because the two axes are not alike: overscroll, snapping and correction of the rows are the
  page's, and those of the columns the inner scrollable's. A free canvas that pans in every direction
  is `InteractiveViewer`'s work and not this one's.
- Bad, because rows inserted above the window move what shows: a uniform axis corrects nothing, as the
  fixed-extent list does not, and a varied one corrects what its answers moved, as the varied list does.
- Bad, because columns cannot be corrected in the pass that measured them. A varied axis across is
  exact up to the list's limit of 10,000 tracks, and past it the width is an estimate. A
  listed one is exact.
- Bad, because a merged cell has no key of its own: one that begins outside the region is not built.
  Spans are left out.
- Neutral, because `SliverTable` stays: its columns are sized by their content and are all built. The
  documentation of each names the other.

### What acceptance writes

- `requirements.md` R16, `design-parity.md` W16 and `tasks.md` RC25 of the render-object-coverage
  spec: `RenderTwoAxisViewport` and `TwoAxisLayout` become `RenderSliverCells` and `CellAxis`, the
  tests `harness_two_axis_viewport_*` become `harness_sliver_cells_*`, the host tests move to
  `tests/cell_host.rs`, varied extents join the first change, and the first task is the sliver forms
  of the listener and the detector.
- ADR-0453: §10, "A box that builds on demand has no kind", needs none; §2 item 6 and §3 lose the box
  that records a demand, §3 and the Confirmation name the sliver and its tests. The record of a lazy
  host in the box's layout leaf (`erased_layout.rs`) has no user left and is deleted.
- ADR-0521 §3: `Lazy<E, D>` takes the key as its first parameter.
- ADR-0168: a target may be covered at both ends, and a scope of one axis hands on the target's extent on
  the other.
- `docs/gaps.md`: one bullet for each of §1 to §6, which RC25 removes.

### Confirmation

- **flui-objects**, `tests/harness/sliver_cells.rs`, each named `harness_sliver_cells_*`:
  `builds_only_the_visible_region`, `builds_the_same_region_scrolling_either_way`,
  `hits_the_child_painted_last`, `hits_a_pinned_cell_before_the_cell_it_covers` (leading and trailing,
  row and column, each axis forward and reversed), `a_declined_pinned_cell_hits_no_cell_under_it`,
  `pushes_no_clip_when_nothing_overflows`, `never_clips_with_clip_none`,
  `leaves_a_hole_for_a_declined_cell`, `keeps_a_pinned_cell` (ADR-0265),
  `cost_does_not_grow_with_its_extent`, `builds_no_pinned_track_past_the_window`,
  `refuses_an_extent_no_track_can_have`, and `pinned_rows_stand_in_the_sliver` (under a pinned app bar,
  in a `SliverMainAxisGroup`, scrolled partly in, leaving, shorter than the window, and in a viewport
  that shrink-wraps).
- **flui-view**, `tests/cell_host.rs`: two keyed cells moved onto each other are swapped, a released
  keep-alive cell leaves in the frame its release schedules, and a declined cell is asked for once.
- **flui-widgets**: the drag, contact and resize tests R16 names;
  `a_table_between_two_cards_scrolls_with_its_page`,
  `a_sideways_drag_or_wheel_on_a_cell_of_a_page_moves_the_columns`,
  `a_free_drag_moves_the_page_and_the_columns_in_one_sequence`,
  `a_cell_the_focus_comes_to_shows_beside_the_pinned_ones` (both ends, both axes, each reversed),
  `a_cell_above_or_below_the_window_is_revealed` (by the focus and by assistive technology),
  `a_slow_mouse_drag_on_a_free_table_moves_the_columns`, `a_table_whose_columns_fit_is_still_a_table`,
  `a_cell_is_announced_at_its_row_and_column`,
  `assistive_technology_scrolls_the_columns_and_reads_the_cells_beside_the_window`.
- **The compiler:** `InBox` refuses `Lazy`, as ADR-0521's compile-fail case holds.

## Pros and cons of the options

### 1. A sliver of cells

- Good, because the viewport, its cache, clip, correction, reveal and settling are the ones every page
  has.
- Good, because the page may hold other slivers beside it (#133170).
- Bad, because the second position belongs to a scrollable that has no viewport of its own: its input,
  its semantics and the reveal have to learn the sliver, and a step across asks more of the viewport
  (Targets).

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

### 8. One recognizer and the nested chain

- Good, because a step that crosses two scrollables, its fling and its overscroll already have one
  owner, and a panic of a listener one rule.
- Good, because `Locked` is what a pager over a list does and adds nothing.
- Bad, because the remainder on the other axis is offered to every scrollable between the two.

### 9. Two contacts

- Good, because both owners are alike.
- Bad, because the sliver's owner is already under the page's in the chain, so the page would hear the
  contact twice: as its own and as the remainder of the other.
- Bad, because the end, the cancel and the panic of each are then rules of a new entry.

## More information

- **Held on `main`:** one release starts a run on each of two axes in one sequence, for a finger, a pen
  and a mouse (`one_release_flings_a_viewer_and_its_page_on_an_axis_each`), and a viewport serves the
  settled geometry of a sliver no change reaches (Targets).
- **Read in the sources:** what each adapter passes on of a cell's place (§6). No screen reader ran.
- **Elsewhere.** CSS tables pin through sticky cells, which stay in the document, and web grids
  render pinned, windowed and pinned runs of columns, which is `AxisRuns`. A search found no lazy layout
  over two axes in Compose itself; third-party ones exist
  ([LazyMatrix](https://github.com/kishore-bot/LazyMatrix)).
- **To revisit:** spans of cells, and nested semantic regions for the rows.
