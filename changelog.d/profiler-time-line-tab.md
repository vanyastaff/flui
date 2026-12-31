### Added

- **`flui inspect`**: a "Time line" tab. While "Record" is on, the app times every build, layout
  and paint of the window, and the tab draws them as nested bars on one axis of time, under the
  raster steps and the GPU passes of each frame. A wheel zooms, a drag moves, Page Down and Page
  Up go from one frame's work to the next, and a bar says what it timed, how long it took, its
  frame and the line that created its view.
- **`flui-driver`**: `time_line::TimeLine`, which reads the three journals of `perf.read` and
  joins them into segments, each with its frame number, its raster steps and its GPU passes.
