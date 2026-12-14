### Changed

- `SurfaceBlitter` (`blit`, `present_transform`), `GpuMipmapGenerator` (`mipmap_downsample`), and `SsaaDownsamplePipeline` (`box_downsample`) now synthesize an oversized CCW fullscreen triangle from `@builtin(vertex_index)` with empty vertex buffer layouts, eliminating three static GPU vertex buffers and per-pass vertex buffer bindings (`flui-engine`).
