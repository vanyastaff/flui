### Added

- `TestWindow::drawn_by` in `flui-testing` mounts a test's window with a renderer that keeps its
  image between frames, and `Tester::recompute` compares that image with the scene drawn whole: a
  frame whose damage missed a changed pixel fails at `Seam::Pixels`, by the row of device pixels.
  The renderer is a `flui_testing::frame::Present`.
- A frame capture's header says what the window's renderer made of the frame (`CapturedRenderer`,
  a `renderer=` line), and `TestError::NotDrawn` names a renderer that gave no image to compare.
