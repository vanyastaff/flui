### Added

- `flui-engine` counts the GPU work each frame encodes: render passes, pipeline binds, bind group
  binds, draws and texture copies. The engine's frame trace event carries the counts. Under the
  `testing` feature, `FrameEncoder` is public.

### Changed

- Under the `testing` feature, `FramePainter::render_to_view` and `render_to_texture` take
  `&mut flui_engine::testing::FrameEncoder` in place of `&mut wgpu::CommandEncoder`.
