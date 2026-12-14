### Fixed

- Fixed `RenderContainer::set_decoration` to return `RenderUpdateImpact::LAYOUT` when `decoration.border` changes instead of `PAINT` only.
- Added `BoxConstraints::normalize()` and normalized `additional_constraints` in `RenderConstrainedBox` and `RenderContainer`, preventing release `f64::clamp` panics on inverted or `NaN` bounds.
- Fixed `RenderConstrainedOverflowBox::inner_constraints` so single-bound overrides never produce inverted (`min > max`) or negative/`NaN` constraints.
- Sanitized `min_extent` and `max_extent` across persistent header render objects in `PersistentHeaderCore` and guarded `f64::clamp` bounds in `RenderSliverFloatingPinnedPersistentHeader`.
- Added the missing `self.child_is_empty` guard to `RenderFittedBox::hit_test` to match `paint()`.
- Added `sliver_child_is_visible`, `subtree_entries`, and `blocks_hit_slop` barrier recording to `PipelineOwner::hit_test_sliver_subtree_impl`, and routed failed hit-slop probe rollbacks through `walk.discard` and `walk.roll_back`.
- Rejected negative `cross_axis_extent` in `RenderSliverCrossAxisGroup::perform_layout`.
- Gated `RenderBackdropFilter::always_needs_compositing` on `self.enabled && self.has_child` and returned `PAINT | COMPOSITING_BITS` from `set_enabled`.

### Changed

- Added an empty/filtered fast path and inline `SmallVec` scratch buffers to `RevealMap::new`, and switched per-frame working buffers in `RenderSliverCrossAxisGroup::perform_layout` and `reconcile_collections` to inline `SmallVec`.
