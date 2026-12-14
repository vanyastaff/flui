### Fixed

- **flui-semantics**: Unlinked the removed subtree root once in `SemanticsTree::remove`, evicted descendants in `O(N)` before retiring them under `FirstPanic` containment, and skipped `anchor_index` construction in incremental publishing when no anchored relations exist.
- **flui-rendering**: Recycled `served_order`, `unsettled`, `left_out`, `retaken`, and `reach_moved` in `PaintScratch::recycle` (with `left_out` as `FxHashSet`), evicted `last_child_paint_orders` on subtree removal instead of scanning the full map every paint pass, rejected `NaN` coordinates in sliver hit testing, and sanitized negative, non-finite, and zero-divisor inputs in `SliverGridDelegateWithFixedCrossAxisCount` and `SliverGridDelegateWithMaxCrossAxisExtent` (including `NaN` transitions in `should_relayout`).
- **flui-layer**: Short-circuited `close_filtered` when the damage region is `DamageRegion::Unchanged` or `DamageRegion::Full`, and stored pending filter entries in `SmallVec`.
- **flui-interaction**: Eliminated `Vec` cloning in `HitTestHandle::hit_test_at` by moving the hit path out of `HitTestResult`.
