### Added

- `flui-engine` counts the GPU work each frame encodes: render passes, pipeline binds, bind group
  binds, draws and texture copies. The counts join a frame's raster counters and its trace event.
  Under the `testing` feature, `FrameEncoder` is public.

### Changed

- `WgpuPainter::render_to_view` and `render_to_texture` take `&mut flui_engine::FrameEncoder` in
  place of `&mut wgpu::CommandEncoder`.
