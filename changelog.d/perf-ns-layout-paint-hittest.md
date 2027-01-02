### Changed

- Reduced per-frame layout, paint, invalidation, and hit-test overhead in `flui-rendering` and `flui-objects`:
  - Cached `HIT_TEST_STAYS_IN_SIZE` in `RenderFlags` at node construction and added a fast-path AABB rejection in `PipelineOwner::hit_test_subtree` before entering `ensure_stack` and `contain_node`.
  - Upgraded `work_track` once per paint pass on `FragmentComposer` instead of per painted node, and read `is_repaint_boundary_flag()` in `PipelineOwner::enter_node`.
  - Added `RenderTree::get_with_parent` and `get_mut_with_parent` to halve slab lookups during layout and paint invalidation walks, and skipped sorting/reindexing for single-entry dirty queues.
  - Skipped the flex second pass in `RenderFlex` when no child has a flex factor, and fused the two loops in `ViewportCore::commit_positions`.
