### Fixed
- `flui-engine`: cull cached affine/MSDF glyphs against the entry scissor on `RecordingCache` splice, matching cold recording.
- `flui-engine`: reuse up to 4 cached `Scene3d` attachments per target type across multi-viewport frames instead of recreating textures on every viewport switch.
- `flui-engine`: clamp `Scene3d` viewport and live-surface texture dimensions to the adapter's `max_texture_dimension_2d` (capped at 4096) and exclude translucent meshes from opaque shadow-map batches.
