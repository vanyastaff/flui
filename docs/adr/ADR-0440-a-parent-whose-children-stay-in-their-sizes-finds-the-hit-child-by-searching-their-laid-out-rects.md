# ADR-0440: A parent whose children stay in their sizes finds the hit child by searching their laid-out rects

- **Status:** Implemented (2026-12-12)
- **Superseded-by:** [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  for the form of the declaration only (an associated constant)
- **Date:** 2026-12-12
- **Revised:** 2026-12-30: a child the layout leaves out does not end the lending (§2), and the runs of a
  wrap, a table and a grid are read off the rects (§6);
  2027-01-01: Confirmation names `crates/flui-rendering/tests/hit_test_pipeline.rs` directly
- **Related:** [ADR-0017](ADR-0017-build-during-layout-callback-seam.md) (the placement stamp a
  lent rect is read under), [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md)
  (a hit-test visit runs contained), [ADR-0113](ADR-0113-finite-inverse-hit-admission.md) (what a
  hit-test transform admits), [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  (a tracked transform is hit where its track puts it)
- **Sources:** `flutter/flutter@ab2912035e packages/flutter/lib/src/rendering/box.dart:2957`
  (`RenderBox.hitTest` gates on its size), `box.dart:3364-3383` (`defaultHitTestChildren` tries
  every child from the last), `packages/flutter/lib/src/rendering/flex.dart:1387-1389`
  (`RenderFlex.hitTestChildren` calls it)

## Context and problem statement

`RenderFlex::hit_test` tested its children one by one from the last painted until one was hit, as
Flutter's `RenderFlex` does through `defaultHitTestChildren`. A pointer over an upper row of a
3 000-row `Column` therefore entered nearly 3 000 children per hit test, and every pointer event and
every check of a resting pointer paid it: the dashboard's `hover_row` visited 676 nodes at 300 rows
and 6 078 at 3 000 (`perf/baseline/dashboard_hover_row_{300,3000}.toml`).

A flex lays its children out one after another along its main axis, so the child under a point is
the one whose laid-out interval holds the point's main coordinate, which a binary search finds.
The search is only right if no child is hit outside its own laid-out rect, and nothing held a child
to that: a `RenderTransform`, a `RenderFractionalTranslation`, a
`RenderAnimatedTransform`, a follower, a `RenderContainer` with a transform and a `RenderHitSlop`
are all hit outside their size on purpose, and any `hit_test` may claim a point its walk hands it.
Which nodes may a parent leave out of a hit test, who guarantees it, and in which crate does the
search live?

## Decision drivers

- A hit test of a flex with n disjoint children reads O(log n) child rects and enters O(1) children.
- The result is exactly what the child-by-child scan gives: the same child, the same path, the same
  transforms, for every configuration a flex can lay out.
- The property a parent relies on is enforced where it can be, not trusted: a render object that
  claims it and is wrong must not change a hit.
- A child moved since the last layout, reordered, added, or laid out by another pass is never found
  by a stale rect.
- No public signature a render object implements changes; a type that does nothing new behaves as
  before.

## Considered options

1. A per-type declaration that the walk enforces, a per-parent flag recorded at layout, and a
   search over the laid-out rects the walk lends the parent.
2. The parent searches its own children's offsets with no declaration.
3. A hit bound per subtree, the union of what each subtree can be hit in, kept by layout.
4. A spatial index of each parent's children, built at layout.

## Decision

Chosen option: 1, because it is the only one that keeps the scan's result for every child, costs
the walk a few reads per node, and asks nothing of a type that does not opt in.

§1 **The declaration.** `RenderBox::HIT_TEST_STAYS_IN_SIZE: bool`, `false` by default, states that
the type is hit only inside its laid-out size. `RenderObject::hit_test_stays_in_size()` exposes it
to the walk through the blanket implementation. The walk (`hit_test_subtree_impl` in
`crates/flui-rendering/src/pipeline/owner/hit_test.rs`) holds a declaring node to it: a position
outside `0 <= x < width && 0 <= y < height` misses before the node's transform, expanded area or
`hit_test` is asked, so neither the node nor anything below it is hit outside its size. A debug
build asserts that a declaring node has no hit-test transform, no follower shift and no expanded
hit area, the three ways a node reaches outside its size before its `hit_test` runs; the assertion
runs inside the node's contained visit, so a release build leaves the case to the size gate and a
debug build reports it as the visit's panic.

§2 **The flag.** `LentChildren::commit_placement` sets `RenderFlags::CHILDREN_STAY_IN_SIZE` on the
parent when every child it shows was laid out by this pass and declares §1, and clears it
otherwise. A child the layout left out by name is hit nowhere and clears nothing. The walk trusts the
flag only while the parent is not marked for layout, since a
membership edit or a reorder marks it, and a failed layout leaves it marked.

§3 **The lent rects.** While §2 holds, the walk lends the parent's hit-test context a read-only
`ChildRects` over the children's committed offsets and sizes; no parent mirrors its children's
offsets. A rect is read only for a child the parent's last layout stamped (ADR-0017), that declares
§1, and whose box geometry is committed; any child without one makes the search give up.
`RenderObject::hit_test_raw_with_child_rects` is the provided method the walk calls with the rects;
its default forwards to `hit_test_raw` and ignores them, so `hit_test_raw` keeps its signature.

§4 **The search.** `BoxHitTestContext::hit_test_children_in_sequence(axis)` is the one entry for a
parent that places its children one after another along `axis`, in index order or its reverse,
none overlapping the next. With rects lent it reads the direction from the first and last rects,
binary-searches the last child that starts at or before the position along the axis, walks back
from it until it has read two children with a main extent (any child before those ends before the
position), collects the ones whose rect holds the position with the walk's own subtraction and
comparisons, and enters them from the highest index. Without rects, or when the search gives up, it
tests every child from the last. Both paths enter children through
`hit_test_child_at_layout_offset`, so the path and its transforms are the scan's.

§5 **Who uses it.** `RenderFlex` is searched by §4 when its spacing is not negative (`in_sequence`, ADR-0521 §6):
the free space is never less than zero, so alignment only adds space between children, and
negative spacing overlaps them. With negative spacing it scans as before. The widget `ListBody`
holds a flex.
Every box of `flui-objects` whose `hit_test` misses outside its size before anything else, and that
has no hit-test transform and no expanded hit area, declares §1; the shared single-child `hit_test`
(`forward_single_child_box_hit_test!`) declares it with the body that keeps it. The few that are hit
outside their size are a list in the test
`flex_hit::each_box_says_whether_it_is_hit_outside_its_size`, which walks the catalog of all render
objects, so a new box is on one side or the other.
`RenderGrid` and `RenderTable` are searched by §6; the slivers do not search yet.

§6 **Runs.** `RenderWrap` names the directions of its runs (`in_runs`, ADR-0521 §6) and keeps no list of them:
a list would be a second copy of what the rects say. A binary search over where each child starts across
the runs ends in the run that holds the position or at one of its ends, however the children stand in
that run, since every child of a run above starts above the position and every one of a run below starts
below it. From there the children are read one by one, a run ending where a child does not stand past the
middle of the one before it, which a rounding step cannot reach: the runs on both sides of that place, and
one more for a position within a rounding step of
its end. That is O(log n) rects and one of each child of three runs. The last child is read apart, since
the indicator of a wrap that stops stands after hidden children, which the search passes over by the
placement stamp. A table names its rows so, and a grid does while its children, in their order, lie row
after row, each in one row and inside its cell: its layout keeps that answer (`#[keeps(..)]`), and without
it every child is tested.

### Consequences

- Good, because a flex of declaring children answers a hit test in O(log n) rect reads and enters
  the row and at most one child at a point; `hover_row` no longer grows with the rows.
- Good, because a type that declares wrongly cannot change a hit: the walk's gate rejects what it
  would claim outside its size, and the debug assertion names a declaration with a transform.
- Good, because a parent whose children do not all declare, or whose layout is stale, gets the scan
  it had, with no state to invalidate by hand.
- Bad, because a child that does not declare (a `Transform`, a `RenderHitSlop`, any third-party
  box) turns the search off for its whole row, until it is opted in.
- Bad, because the declaration is a promise about `hit_test` the compiler cannot check; the walk
  makes a broken promise a miss outside the size, not a wrong hit elsewhere.
- Neutral, because `ChildRects` and `hit_test_raw_with_child_rects` are new public names, hidden
  from the docs as the walk's seam to the box protocol; no existing signature changed.

### Confirmation

- `hit_test_pipeline::a_node_that_stays_in_its_size_is_not_hit_outside_it` and
  `hit_test_pipeline::a_declaring_node_with_a_hit_transform_is_a_debug_assertion`
  (`crates/flui-rendering/tests/hit_test_pipeline.rs`) pin §1.
- `hit_test_pipeline::a_hit_test_counts_the_nodes_it_enters` pins the counts of §4 and the scan
  when one child does not declare.
- `flex_hit::harness_flex_hit_search_matches_the_linear_scan`
  (`crates/flui-objects/tests/harness/flex_hit.rs`) compares the search with a twin forced to scan
  in 864 configurations: both axes, both text and vertical directions, all six main and three
  cross alignments, spacing 0 and 8, and 50 children of varied size including empty ones, with
  whole sizes, fractional sizes and fractional sizes overflowing the flex. It hits at the start,
  middle and end of each child, a quarter and one rounding step before each edge. It holds each
  point to two nodes entered and to eleven rect reads, a bound some point reaches
  (`PipelineProbes::hit_test_child_rects_read`, which counts §4's reads where a node count cannot
  see a search that reads every rect).
- `harness_flex_hit_raw_tests_each_child_from_the_last` pins that `hit_test_raw`, which lends no
  rects, passes the child count through.
- `harness_flex_hit_stops_searching_once_a_child_stops_declaring` pins that a layout placing a
  child that does not declare clears §2's flag, and
  `harness_flex_hit_search_out_of_sequence_is_a_debug_assertion` that a debug build names a parent
  that asks §4 to search children out of sequence.
- `harness_flex_hit_with_negative_spacing_tests_every_child`,
  `harness_flex_hit_reaches_a_child_moved_out_of_its_slot` (a transform, a fractional translation,
  a hit slop and a container's transform) and `harness_flex_hit_after_a_reorder_tests_every_child`
  pin §5's spacing gate, §2's flag and §2's layout gate.
- `perf/baseline/dashboard_hover_row_{300,1000,3000}.toml` hold `hit_test_nodes_visited`.

## Pros and cons of the options

### 1. A declaration the walk enforces, a flag at layout, a search over lent rects

- Good, because the walk checks the declaration at the one place every hit passes.
- Good, because the flag costs one bit and is recomputed by the layout that moves the children.
- Good, because the rects are the committed geometry the walk already reads, so there is no second
  copy to fall out of date.
- Bad, because every type that should take part is opted in one by one, after reading its
  `hit_test`.

### 2. The parent searches its own offsets with no declaration

- Good, because it needs no new trait item.
- Bad, because a `Transform` child moved into its neighbour's slot is no longer hit: the search
  reads where the child was laid out, not where it is hit.

### 3. A hit bound per subtree

- Good, because it would let every parent skip children whose bound misses, transforms included.
- Bad, because every layout and every transform or track change would recompute a union up the
  tree, and an expanded hit area resolves against the whole walk, not one subtree.
- Bad, because a subtree bound does not give a search order; a flex would still need option 1's
  ordering to stop at one child.

### 4. A spatial index per parent

- Good, because it handles children that overlap.
- Bad, because a flex's children never overlap, so the index buys nothing a sorted list does not,
  and building one allocates at every layout of every parent.

## More information

Flutter's `RenderBox.hitTest` gates on its own size, yet any subclass can override it, and
`defaultHitTestChildren` therefore tries every child (sources above). The same holds for FLUI's
default `hit_test`, which is why the search needs a declaration and not only a gate. Revisit when a
parent that does not lay its children out in one sequence (a grid, a wrap, a table) needs the same
bound: those need their own ordering, not a different declaration.
