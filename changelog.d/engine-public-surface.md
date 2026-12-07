### Removed

- `flui_engine::WgpuPainter`, the immediate-mode painter below the scene (now `FramePainter`). A
  frame is drawn on a `flui_painting::Canvas`, its display list put into a `flui_layer::Scene` as
  a picture layer, and the scene presented through a `RasterExecutor` over a `GpuContext` (or
  captured by `HeadlessRenderer`). An application draws through a `CustomPaint`, as
  `examples/painting_demo` now does, and `flui-app`'s runners present its scenes. The painter is
  reached only as `flui_engine::testing::FramePainter` under the `testing` feature, for the
  engine's benches.
- `flui_engine::ExternalTextureRegistry`, `ExternalTextureEntry`, `ExternalTextureDescriptor`,
  `ExternalSampling`, `ExternalAlpha` and `ExternalColorEncoding`, reached only through the
  painter; a presentation's textures go through `flui_layer::TextureRegistry`. They are
  reached only through `flui_engine::testing` under `testing`, with the painter.
- `flui_engine::GpuCapabilities` and `flui_engine::ResolvedSurfaceColor`, which no public
  operation returned.
- The module paths `flui_engine::error`, `flui_engine::raster`, `flui_engine::raster_executor` and
  `flui_engine::headless`. Their items are reached from the crate root (`flui_engine::Error`,
  `flui_engine::RasterExecutor`, `flui_engine::HeadlessRenderer`) or from the `device`,
  `executor` and `surface` modules (`flui_engine::executor::PresentOutcome`).

### Changed

- `flui_engine::LIFECYCLE_CAPACITY` and `flui_engine::SlotDomain` (the marker of `SlotId`) are
  reached from `flui_engine::executor`, which replaces `flui_engine::raster_executor`.
