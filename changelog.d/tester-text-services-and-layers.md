### Added

- **`flui-testing`**: `TestWindow::text_services` gives a test window whose input method reads and edits the focused
  field through its store, and `TestPlatform::text_services` the recording of what the window asked of it.
- **`flui-testing`**: `Frame::read_layers` takes what a closure reads of each layer of the presented scene, depth first.
- **`flui-testing`**: `TestPlatform::set_window_frame` changes the window's frame, and `TestPlatform::pipeline_owner` and
  `TestPlatform::with_build_owner` hand a test the render pipeline and the owner of the builds to plant a fault in.

### Changed

- **`flui-testing`**: a headless window refuses an accessibility update that names a node twice.
