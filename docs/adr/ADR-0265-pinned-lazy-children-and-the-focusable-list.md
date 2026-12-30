# ADR-0265: A pinned lazy child is laid out and announced outside the band, and a focusable list is one Tab stop that pins its row

- **Status:** Accepted (2026-10-29)
- **Date:** 2026-10-29
- **Supersedes:** [ADR-0056](ADR-0056-keep-alive-is-an-element-side-lease.md), "A parked child is
  not moved", for a pinned child only: a pinned child outside the band is laid out, where a held
  child is not.
- **Superseded-by:** [ADR-0453](ADR-0453-lazy-children-are-requested-by-a-typed-key.md) §6, for §1 (the pinned set
  by index, its watch and its marks) only.
- **Related:** [ADR-0053](ADR-0053-one-lazy-child-lifecycle-for-multi-box-slivers.md) (the band
  eviction a pin exempts a child from), [ADR-0026](ADR-0026-focus-traversal-seam.md) (the
  traversal entry a focusable list registers), [ADR-0054](ADR-0054-the-viewport-commits-one-result.md)
  (the one result a viewport commits, which a pinned child adds nothing to)
- **Revised:** 2026-12-08: `RenderTreeSliver` joins the lazy slivers that lay a pinned child out
  outside the band; the context, §2 and the confirmation name it.

## Context and problem statement

A keep-alive hold keeps a lazy child's element state through band eviction, and the sliver leaves
the held child attached but not laid out (ADR-0056). Its placed-generation stamp goes stale, so
paint, hit testing and semantics all skip it. That is right for a half-typed row the user scrolled
away from, and wrong for the row that has keyboard focus: a screen reader loses the focused node,
focus geometry reads a rect from a pass that no longer holds, and the next arrow key has nothing to
move from. The lazy multi-box slivers are `RenderSliverList`, `RenderSliverVariedExtentList`,
`RenderSliverFixedExtentList`, `RenderSliverGrid`, `RenderSliverCarousel`, `RenderTreeSliver` and
`RenderSliverWheel`,
driven by `SliverAdaptorManager` in `flui-view`.
How does a lazy child stay measurable and announced outside the band without changing what the
sliver paints, hits or reports as its extent?

## Decision drivers

- A focused row scrolled away by the pointer stays focused and in the accessibility tree; the next
  arrow key moves from it.
- The sliver's geometry, anchor correction and measured extents are a function of the band alone:
  a pinned row far away must not move the scroll extent or the anchor.
- The contract is the same on every lazy multi-box sliver: no sliver documents an exception. A
  child another rule of the sliver lays out, a list's stuck header, is that rule's (§2).
- A viewport clip is not a reason a child is unpainted: under `Clip::None` there is no clip.
- No new public surface beyond the lease; the decision stays on the element side, where ADR-0056
  put holds.
- Taking or releasing a pin reaches the render object without a scroll to prompt a relayout.

## Considered options

1. A pin lease in the keep-alive table; the sliver lays out pinned residents outside the band and
   announces them on the record of what its layout shows, without showing them.
2. A held child stays unlaid (ADR-0056 unchanged); focus keeps its last rect, and semantics keeps
   the node from the last pass that placed it.
3. Grow the band to include the focused row.
4. Move the focused row out of the list, into an overlay, while it is out of the band.

## Decision

Chosen option: 1, because it is the only option that keeps a real, current rect for semantics and
focus while leaving the band, and with it the sliver's geometry, untouched.

### §1 A pin is a hold the sliver also lays out

`KeepAliveHandle::pin(&self) -> KeepAliveLease` takes a hold that is also a pin. A pin counts as a
hold everywhere a hold counts (`retain_band` does not evict the child), and the lease's `Drop`
releases both. The table records pins per holder beside the holds and resolves them to children
through the tree when asked, as it resolves holds (`KeepAliveHolds::pinned_children`), so a pinned
row that moves under reconcile or between hosts keeps its pin.

After each band eviction `SliverAdaptorManager` resolves the pinned residents to their logical
indices, keeps those outside the retained band, and hands the set to the render object through
`LazyMultiBoxRender::set_pinned_indices(&mut self, &BTreeSet<usize>) -> RenderUpdateImpact`; a
changed set relays out the sliver and republishes its semantics. The manager registers the host's
`LocalRenderInvalidationHandle` with the table (`KeepAliveHolds::watch_pins`); taking or releasing
a pin marks every watching sliver for layout, clones the handles out of the table before calling
them, and drops the handles whose node has detached. A holder that unmounts with pins notifies the
same way.

### §2 The sliver lays the pinned child out, and nothing else sees it

Each lazy sliver keeps a `PinnedChildren<K>` (`crates/flui-objects/src/sliver/pinned.rs`). After
the band, it lays out every attached child whose key is pinned and that its region does not hold
(a list's stuck header is the region's kept key), under the band's child constraints, at the place
the band would give
it: the virtualizer's offset for that index in `RenderSliverList` and
`RenderSliverVariedExtentList` (the varied-extent list lays it out at its answer: the index's, or
one asked once for a row the index holds none for and kept beside the index, since a pin moves no
offset), `index × item_extent` in `RenderSliverFixedExtentList`, the tile layout's cell in
`RenderSliverGrid`, in `RenderSliverCarousel` the place where it rests on the large keyline (the
keylines at the current offset park every item outside them at an edge, which is no place to
reveal it from), and in `RenderTreeSliver` its row's place as the reveals lay it out, set in by
its depth, at its answer as the varied-extent list takes it (the same `PinnedAnswers`), and in
`RenderSliverWheel` its place on the flat list, since it has none on the cylinder. The child
gets a fresh placed-generation stamp, so semantics and focus see it at a current rect.

Its extent goes into none of `scroll_extent`, `paint_extent`, `cache_extent`, the anchor
correction or `Virtualizer::set_measured`. The sliver announces its slot on the record of what
the layout shows (`SliverParts`, `crates/flui-objects/src/shown.rs`), which paint, hit testing
and the semantics visit read: an announced child is published and neither painted nor hit, since
a freshly stamped child would otherwise be painted and hit.

The one child this section does not govern is the stuck header of a `RenderSliverList` or
`RenderSliverVariedExtentList` with sticky rows (`SliverList::sticky_rows`,
`crates/flui-objects/src/sliver/sticky_rows.rs`). A pinned or held child that is the list's stuck
header is laid out, shown, painted, hit and measured by the sticky rule instead
(`crates/flui-objects/src/sliver/band_parts.rs`): the pinned step skips its index; outside the
band the sticky step lays it out under the band's child constraints and stores its extent through
`Virtualizer::set_measured` and the anchor correction, as the band stores a row's; inside the band
or out, the sticky step places it at its stuck offset and shows it last, so it is painted over the
rows and hit before them, and its extent is the list's `max_scroll_obstruction_extent`. Every
other pinned child outside the band follows the rules above.
Where the walk already returns a correction, the sticky step leaves a header outside the band to the
layout that follows it: a header that moved the anchor back by as much would cancel the correction, and
the rows would stay where the walk put them before the header was measured.

### §3 A focusable list is one Tab stop, and its row holds the pin

A focusable `ListView` registers one traversal entry (ADR-0026): Tab enters the remembered row,
or the first visible one; arrows, Page Up/Down and Home/End move inside it. The row's focus marker
holds a pin while the row has primary focus or is the list's remembered row; on a change it takes
the new pin before it releases the old one. The bound on built rows is therefore the band, the
cache and one pinned row.

The list's accessible name is the label of the lazy sliver's own list node
(`SliverMultiBoxAdaptor::semantics_label`, which `SliverGrid` and `GridView` take too), not a
label node wrapped around it. While the list has rows its focus node publishes nothing; the rows
are announced, each through its own focusable content. An empty list publishes one focusable list
node named by `empty_label`, so Tab still stops on it and a screen reader can focus it. The row
marker does not merge the row into a `ListItem` node: the list item and the button roles of a
row's content conflict, and the row's position in the set comes from the sliver's collection.

The focus state lives in the row markers and a controller the list provides; it does not read the
`ListView` viewport, so a sliver inside a `CustomScrollView` can host the same markers later.

### Consequences

- Good, because a focused row scrolled away stays in the accessibility tree at a current rect, and
  the next key moves from it.
- Good, because the sliver's geometry is unchanged by a pin: the harness compares it with the
  unpinned run.
- Good, because the lazy slivers share one implementation of the pinned slot.
- Bad, because a pinned row costs a layout per frame while it is pinned; one row per focusable
  list bounds it.
- Bad, because the pinned child's offset in `RenderSliverList` is the virtualizer's estimate, not a
  measurement; in `RenderSliverVariedExtentList` it is exact once every item before it is asked,
  which a count within its eager limit does in one layout, and an estimate otherwise; it is exact
  in the fixed-extent list and the grid.
- Neutral, because a pinned child outside the cache stays in the semantics tree only below a reveal
  ancestor (a scrollable answering `ScrollIntoView`), as any laid-out child past the cache does.

### Confirmation

- `harness_lazy_slivers_keep_a_pinned_child_out_of_band` (`crates/flui-objects/tests/render_object_harness.rs`):
  on every lazy sliver, under `Clip::HardEdge` and `Clip::None`, the pinned row is laid out at its
  place, announced, not painted, adds nothing to the sliver geometry, and leaves the tree when
  unpinned; it fails with the pinned slots shown instead of announced, or the pinned layout
  removed.
- `harness_a_stuck_header_that_is_also_pinned_is_shown_at_the_sticky_offset`
  (`crates/flui-objects/tests/harness/sticky_rows.rs`): on `RenderSliverList` and
  `RenderSliverVariedExtentList`, a stuck header that is pinned outside the band is laid out once,
  at the sticky offset, and hit; `a_focused_sticky_header_is_painted_and_hit`
  (`crates/flui-widgets/tests/sticky_rows.rs`) holds the same for a header focused far above the
  band.
- `harness_a_stuck_header_that_grows_as_a_row_shrinks_leaves_the_rows_in_place` (the same file): the
  walk's correction and the header's are returned one a layout, so two that cancel leave no row
  misplaced.
- `harness_varied_extent_list_lays_an_item_out_at_exactly_its_extent`
  (`crates/flui-objects/tests/harness/varied_extent.rs`): a pinned item of
  `RenderSliverVariedExtentList` and of `RenderSliverList` outside the band is laid out and painted
  at its stored extent, exactly as in the band, after offsets that do not subtract back to it,
  and a varied-extent list above its eager limit lays it out at its answer after an invalidation
  forgets every answer the index held.
- `harness_tree_sliver_lays_a_pinned_row_out_at_its_own_extent`
  (`crates/flui-objects/tests/harness/tree_sliver.rs`): a pinned row of `RenderTreeSliver` above
  its eager limit, outside the band, is laid out at its answer, asked once, not at the estimate.
- `a_pinned_row_stays_announced_until_its_pin_is_released` (`crates/flui-widgets/tests/lazy_list.rs`):
  a pinned `ListView` row keeps its state and its node while scrolled away, and is evicted on the
  frame after the pin drops, with no scroll; it fails without the watcher notification or without
  the manager handing the pins to the render object.
- `list_keyboard_navigation` (`crates/flui-widgets/tests/keyboard_focus/list.rs`): over 10 000
  rows, Tab stops once, the arrows, Page Up/Down, Home and End move between rows, a held Page
  Down never builds more rows than the pointer-scrolled list plus the pinned one, and Shift+Tab
  returns to the remembered row; it fails with every row pinned or with Page Down skipping the
  visible edge.
- `focused_row_is_pinned_while_scrolled_away`: the focused row keeps focus while the pointer
  scrolls 200 000 px away, the scroll stands, and the next arrow moves from that row; it fails
  without the pin.
- `the_list_node_carries_the_list_name`, `an_empty_list_is_a_tab_stop_with_its_empty_label` and
  `a_lazy_sliver_names_its_collection` (`crates/flui-widgets/tests/collection_semantics.rs`):
  the name is on the one list node, and an empty list is a focusable list node named by its
  empty label.

## Pros and cons of the options

### 1. Pin lease, laid out outside the band, announced and not shown

- Good, because semantics and focus read a rect from the current pass.
- Good, because the band and the geometry stay a function of the scroll position alone.
- Bad, because the record of what the layout shows carries a third state, announced, beside shown
  and absent: a laid-out child with a fresh stamp is published, and only the record keeps it out
  of paint and hit testing.

### 2. Keep the held child unlaid

- Good, because nothing changes.
- Bad, because the focused node leaves the accessibility tree the moment it leaves the band.
- Bad, because focus geometry and `ScrollIntoView` aim at a rect from a pass that no longer holds.

### 3. Grow the band to the focused row

- Good, because the row is an ordinary band member.
- Bad, because the band then spans every row between the viewport and the focused row: scrolling
  ten thousand rows away builds ten thousand rows.

### 4. Move the focused row into an overlay

- Good, because the list's band stays untouched.
- Bad, because the row changes parent while focused, which loses its render state, its semantics
  position in the list ("5 of 40") and every ancestor it reads inherited data from.

## More information

Flutter keeps a focused row alive through `AutomaticKeepAlive` and drops it from layout and
semantics outside the cache (Flutter 3.50.0, `flutter/flutter@ab2912035e`
`packages/flutter/lib/src/rendering/sliver_multi_box_adaptor.dart`, `_keepAliveBucket`), so a
screen reader loses the focused row there too. Revisit if a list ever needs more than one pinned
row per focus owner, which would change the build bound in §3.
