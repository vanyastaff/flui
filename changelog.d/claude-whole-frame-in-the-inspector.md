### Added

- **`flui-protocol`** (0.98): a `window.frame` event says what the frame's raster took (`raster`:
  the whole, the wait for its thread, the steps it ran, the pipelines built, the engine's GPU
  memory), the bytes of counted heap (`heap_bytes`) and, for an earlier frame, what it took on the
  GPU (`gpu`).
- **`flui inspect`**: a frame's bar holds its raster and its GPU time above its build, layout and
  paint, a frame whose raster alone took longer than the display shows a frame is marked late, and
  a chosen frame lists its raster steps and the memory the app held.
