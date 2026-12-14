### Security

- Added `O_NOCTTY` to Unix `portal::launcher::open` and `dialog::write::write_into`, rejected non-regular/non-directory and unlinked (`nlink == 0`) descriptors as `LaunchError::NotADocument` in `portal::launcher::judge_opened`, and checked target regular-file write permissions before `dialog::write::write_beside` so saving over a read-only regular file on Unix fails with `PermissionDenied` instead of unlinking it through `rename`.

### Fixed

- Rejected non-finite `draw_circle`, `draw_oval`, and `draw_arc` geometry with `GeometryError::NonFinite`, skipped degenerate zero/negative-radius circles, empty ovals, and zero-sweep arcs so instanced SDF fringes draw no ghost pixels, and evaluated `draw_oval`/`draw_arc` `SrcOver` affine transforms in `f64` before `f32` packing.
- Eliminated steady-state heap allocations in `LayerDiffer::diff` via ping-pong `Frame` storage, flat `boundary_effects` ranges, pre-ordered `boundary_order`, reusable `DifferScratch` vectors, and stack `SmallVec` buffers in `Closures::extend_groups` and `close_over`.
- Replaced `O(N^2)` `PathCache` eviction and per-frame `O(N)` idle scans plus `O(E log E)` `GlyphAtlas` overflow sorting with `O(1)` intrusive doubly linked recency queues, added slice-based `PathCache::insert_slices` admission checks before allocating owned geometry buffers, precomputed `ProgressMap::inverse` knots for slice-based `Morph::new` lookup, and accelerated `Path::op` boolean operations to subquadratic `O(N log N)` via x-sorted sweep pruning, a spatial vertex hash grid, and implicit binary interval max-trees for midpoint clearance and ray winding.

