### Added

- **`flui inspect`** shows the app's last 300 frames as bars: what build, layout and paint took, which
  frames took longer than the display shows one, and which an input led to. A click on a frame, or the
  arrow keys, tells the inputs that led to it, what came of the gestures, and the code of the app that
  ran, by file and line.
- **`flui-protocol`** (0.73): `FrameEvent::work` says what a frame took on the UI thread,
  `FrameEvent::inputs` and `FrameEvent::trail` which entries of the input journal and of the app's
  trail led to it, and `FrameEvent::time_us` is filled. `TrailParams::until` reads such a part of the
  trail alone, and `TrailParams::window` leaves out what ran in other windows.
  `Recording::recorded_as` is the number the rows of a recording have for its window.

### Changed

- **`flui-protocol`**: `Event::WindowFrame` holds its `FrameEvent` in a `Box`, and `Recording::new`
  takes `recorded_as` as its third argument.
- **`flui-foundation`**: `trail::Query` has `until`, the last entry to read.

### Fixed

- **`flui mcp`** says of a tool whose `window` may be left out what that means there. It said of each
  that the app's only window was taken.
- **`window.frame`** tells a frame that the GPU reported lost after it was told as presented under
  that frame's number. It was told as a frame of its own, and nothing said which one had failed.
