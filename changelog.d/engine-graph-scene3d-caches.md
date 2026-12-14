### Fixed

- **`flui-engine`**: prevented `RenderGraph` clear-folding from skipping past an MSAA `resolve_target` and preserved `StoreOp::Store` on MSAA attachments loaded by a later pass.
- **`flui-engine`**: prevented double sRGB decoding of live 2D surfaces in `pbr.wgsl` on hardware `*_Srgb` and linear `Rgba16Float` targets, and restricted `Scene3d` shadow-light discovery to the 4 uploaded lights.
- **`flui-engine`**: preserved non-`SrcOver` Porter-Duff blend modes when an oversized SSAA path falls back to direct tessellated replay.
- **`flui-engine`**: cleared rejected driver pipeline-cache blobs from storage in `PipelineStore::load`, stopped `EncodeWorker` from encoding queued jobs on drop, and skipped non-finite `GlyphRoute::Field` glyph bounds.
