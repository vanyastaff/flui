### Added

- **`flui-testing`**: `Frame::clip_rects` reads how and where the frame clips, and
  `Frame::inherited_dependents` how many views depend on each inherited view.
- **`flui-testing`**: `TestPlatform` gives a test the window's animation registry (`vsync`) and its
  signals (`signals`, `writer`), asks for a hot reload (`hot_reload`), holds and releases background
  work (`hold_background`, `release_background`, `pending_background`), and sets how many times a
  frame goes back for list rows (`set_lazy_passes`).

### Changed

- **`flui-testing`**: `SharedSignal` is `flui_testing::fixture::SharedSignal`, in place of
  `flui_testing::widgets::SharedSignal`.
- **`flui-testing`**: `Tester::pump_for` by zero runs one frame at the time of the last, where it ran
  none: an animation started since counts from there.
