### Added

- `SliverConstraints::calculate_paint_offset` and `SliverConstraints::calculate_cache_offset` provide canonical pure paint- and cache-window intersection math, and `flui_rendering::testing` exports `BoxLayoutHeapMeter` and `SliverLayoutHeapMeter`.

### Changed

- `RenderGrid`, `tracks::resolve`, and `RenderSliverMainAxisGroup` now store per-layout track, placement, span, and child-offset scratch buffers inline via `SmallVec` (up to 8 tracks / 16 cells in `RenderGrid` and up to 8 children in `RenderSliverMainAxisGroup`), eliminating per-layout heap allocations in the inline budget.
- `RawSliverLayoutContext::from_erased` now reads child geometry directly from `ErasedSliverLayoutContext::child_geometry` instead of allocating a per-sliver `Vec<Option<SliverGeometry>>` proxy cache on every layout pass, and `flui-rendering`'s dry-layout and intrinsic query walks now check per-node layout caches before copying child links into inline `SmallVec` slices.

### Fixed

- `SliverConstraints::calculate_cache_offset`, `RenderSliver::calculate_cache_offset`, `RenderSliverPadding`, and `virtualized_band::constraints_to_scroll_window` (`RenderSliverList`, `RenderSliverVariedExtentList`, `RenderTreeSliver`) now end the cache window at `scroll_offset + cache_origin + remaining_cache_extent` rather than `scroll_offset + remaining_cache_extent`; `RenderSliverPadding::child_constraints` advances `cache_origin` by `before_pad_cache` into `-child_scroll_offset..=0.0` and clamps derived child paint and cache extents at zero.
- `RenderSliverMainAxisGroup` now adds `cache_extent_correction` when deducting a child's `cache_extent` from `remaining_cache_extent`, clamps `remaining_paint_extent` and `remaining_cache_extent` at zero, and propagates `max_scroll_obstruction_extent` from pinned children onto its returned `SliverGeometry`.
