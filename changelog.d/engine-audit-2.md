### Fixed

- **`flui-engine`**: prevented `RenderGraph` clear-folding from skipping past an MSAA `resolve_target` (which would clear resolved pixels) and preserved `StoreOp::Store` on MSAA attachments loaded by a later pass.
- **`flui-engine`**: prevented double sRGB decoding of live 2D surfaces in `pbr.wgsl` on hardware `*_Srgb` swapchain formats and restricted `Scene3d` shadow-light discovery to the 4 uploaded lights.
- **`flui-engine`**: preserved non-`SrcOver` Porter-Duff blend modes when an oversized SSAA path falls back to direct tessellated replay.
- **`flui-engine`**: cleared rejected driver pipeline-cache blobs from storage in `PipelineStore::load`, stopped `EncodeWorker` from encoding queued jobs on drop, and skipped non-finite `GlyphRoute::Field` glyph bounds.
- **`flui-engine`**: added a 2-slot LRU bind-group cache to `TransformPipeline` (cleared with `SurfaceBlitter::clear_bind_group_cache`), upgraded Early-Z `depth_textures` to a 2-slot LRU cache to avoid thrashing across offscreen layers, and eliminated a redundant `ClipChain` clone in `DrawBatcher::add_tessellated_with_key`.

