### Added

- `flui::testing::scenario`: a test tells the window what the system does with
  `TestPlatform::system_back`, `navigate`, `deliver` (one raw input event),
  `accessibility_listener` and `set_pointer_resampling`, and reads what the window asked of the
  system with `handles_back`, `keeps_screen_on` and `takes_text`. `TestWindow::keyboard` opens a
  window under a keyboard that is already up, and `Frame::background` is the colour a frame clears
  the window to.

### Fixed

- `flui::testing::app::AppRun`: a run that was dropped before it ended no longer leaves its failure
  to the next run on the thread, and a wait returns as soon as the application has ended.
