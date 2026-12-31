### Added

- **`flui-runtime`, `flui-protocol`** (protocol 0.100): a perf span can ask for the window's time
  line. `perf.start` takes `timeline`, and `perf.read` answers one of three journals after
  `since`: `work`, what each build, layout and paint of a frame took, in the order it ran, with
  the view or render object it was about; `frames`, the epoch each frame was handed over under,
  the frame number it was counted as, the steps of its raster and the passes of its GPU work;
  `subjects`, the names and places of creation the events point to. The window keeps one time
  line of 262 144 events while a span that asked runs, and nothing is timed for it otherwise
  ([ADR-0603](/docs/adr/ADR-0603-a-window-keeps-one-time-line-of-its-owners-work-while-a-perf-span-asks.md)).
- **`flui-runtime`**: `FrameSink::keep_frame_timings` and `FrameSink::take_frame_timings`, by
  which a sink hands over when each raster step and GPU pass of a frame ran. `flui-app`'s raster
  host answers them from the engine.
- **`flui-foundation`**: `work_track::WorkTrack`, a ring of 16-byte events an owner writes its
  work to, closed into numbered segments and read by sequence number.
- **`flui-view`, `flui-rendering`**: `BuildOwner::track_work` and `PipelineOwner::track_work`,
  which write each build, layout and paint to a track while it lives.
