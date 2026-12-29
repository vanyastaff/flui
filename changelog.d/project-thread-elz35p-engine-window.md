### Added

- `flui::testing::golden::window_renderer` (feature `golden`) draws a test's window with the engine:
  handed to `TestWindow::drawn_by`, it keeps an image between frames as a window does, so
  `Tester::recompute` finds a stale recording or a partial frame that missed a pixel, and a frame's
  report carries the engine's own raster counts.
- `flui_engine::testing::WindowRenderers` opens those renderers for a crate below the facade.
