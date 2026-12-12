### Added

- **`flui-rendering`**: `RenderBox::HIT_TEST_STAYS_IN_SIZE` (default `false`) declares that a box
  type is hit only inside its laid-out size, and `RenderObject::hit_test_stays_in_size` reports
  it. `BoxHitTestContext::hit_test_children_in_sequence(axis)` tests the children of a parent that
  places them one after another along an axis: when every child declares it and the parent's
  layout is current, it finds the child under the position by a binary search of their laid-out
  rects and enters only that child; otherwise it tests every child from the last. The walk lends
  the rects through the new provided method `RenderObject::hit_test_raw_with_child_rects` and the
  type `ChildRects`
  ([ADR-0440](/docs/adr/ADR-0440-a-parent-whose-children-stay-in-their-sizes-finds-the-hit-child-by-searching-their-laid-out-rects.md)).
- **`flui-rendering`** (`testing`): `PipelineProbes::hit_test_child_rects_read` counts the child
  rects those searches read.

### Changed

- **`flui-rendering`**: the hit-test walk misses a node that declares `HIT_TEST_STAYS_IN_SIZE` at
  a position outside its size before it asks the node anything, and a debug build asserts that
  such a node has no hit-test transform, follower shift or expanded hit area.
- **`flui-objects`**: `RenderFlex`, `RenderMouseRegion`, `RenderListener`, `RenderColoredBox`,
  `RenderSizedBox`, `RenderPadding`, `RenderConstrainedBox`, `RenderDecoratedBox`, `RenderStack`,
  `RenderListBody`, `RenderParagraph`, `RenderRepaintBoundary` and `RenderOpacity` declare
  `HIT_TEST_STAYS_IN_SIZE`.

### Fixed

- **`flui-objects`**: a hit test of a `Row` or `Column` whose children all declare
  `HIT_TEST_STAYS_IN_SIZE` no longer enters every child: it reads O(log n) child rects and enters
  the child under the pointer, so a pointer over a long table costs the same at any row count. A
  flex with negative spacing still tests every child.
