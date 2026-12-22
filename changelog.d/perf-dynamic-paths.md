### Changed

- `flui-engine`: recycle evicted `PathCache` vertex/index buffers on `insert_slices` (cutting dynamic 500-path allocations from 1069 to 119 per frame) and add an `O(N)` triangle-fan fast path for single-subpath convex polygons in `Tessellator::tessellate_flui_path_fill`.
