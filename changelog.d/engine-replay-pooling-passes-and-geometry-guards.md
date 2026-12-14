### Fixed

- **flui-engine**: Validated `draw_vertices` index bounds, `tex_coords` length, and coordinate finiteness, and guarded non-finite and non-positive inputs across `draw_line`, solid and dashed stroke tessellation, `tessellate_circle`, and `tessellate_ellipse`.
- **flui-engine**: Cached unclipped target bindings in an 8-entry LRU sharing a static disabled-clip buffer and cached the identity clip bind group for unclipped tessellated draws.
- **flui-engine**: Merged the initial transparent clear into the final segment on simple opacity and mask layers, reused cached WBOIT resolve bind groups on 3D card scenes, and accelerated over-budget vertex/index buffer eviction with per-bucket tail sorting.
