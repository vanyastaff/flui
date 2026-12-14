### Fixed

- `flui-engine`: Newly uploaded `TextureCache` atlas and standalone entries now start marked as used in their upload frame so same-frame atlas reclamation, budget eviction, and moderate memory-pressure trims preserve textures drawn on that frame; `TextureKey` distinguishes standalone mipmapped requests (`Scene3d` materials and `ImageShader`) from 2D atlas entries so `1x1..=256x256` images coexist in both without corrupting baked 2D atlas UVs; zero and oversized RGBA uploads are rejected before `wgpu` texture creation; and `FramePainter::end_frame_maintenance` drops stale `GpuReplay` image bind groups as soon as `bind_group_epoch` advances.
- `flui-engine`: Wrapped `FragmentProgram` modules now verify all global bindings, per-stage binding visibility, address spaces, pipeline overrides, and stage entry points against the host pipeline layout before `wgpu` shader and pipeline creation.
- `flui-engine`: `Scene3d` direct Cook-Torrance `directBrdf` no longer applies `(1.0 - metallic)` a second time to `diffuse_color`, and `Scene3d` linearizes its `clear_color` when clearing sRGB render targets.
- `flui-engine`: `ImageFilter::erode` preserves HDR `Rgba16Float` channel values above `1.0` instead of clamping its initial accumulator to `1.0`; GPU mipmap generation averages `2x2` taps in premultiplied space before writing straight-alpha mips while hardware-sampled `TextureInstance` draws premultiply post-fetch; and scaled or rotated colour glyphs filter `color_page` in premultiplied space without dark straight-alpha edge fringes.

### Changed

- `flui-engine`: Ordered segment validation queries gradient batches via `O(log G)` binary search (`spans_within`) instead of linear scans, and `prepare_tessellated_geometry` deduplicates identical `ClipUniform` slices and bind groups across tessellated batches in a segment.
