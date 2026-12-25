### Added

- **`flui-protocol`**: `PerfReport::track_ticks` counts the draws of a window's scene that only moved its motion tracks on, with no frame of the window's own, and those that were due while a track moved and did not come; `flui perf record` prints both (#4431).
- **`flui-runtime`**: `RuntimeHostServices::with_track_ticks` installs the host's count.
- **`flui-layer`**, **`flui-engine`**: `TrackTicks`, in `SlotStatus::ticks`, and `TrackCadence::passed_over`.
- **`flui-platform`**: `FrameRequest::track_interval`, how often the window's motion tracks are drawn where that is not as often as its frames.

### Fixed

- **`flui-runtime`**: a motion track that is on its way as its window moves to a display of another refresh rate, or as the machine begins or ends to save energy, goes on at the new rate with the window's next frame, which is asked for; it kept the old rate until the window drew a scene of its own.
- **`flui-native`**: on a machine that saves energy, a frame drawn under a menu or during a resize no longer puts the window's motion tracks back to each refresh of the display.
