### Changed

- `flui_testing::FrameReport::counters` returns a `Vec` and lists what a window's renderer did after
  the frame's own counts, so a perf scenario over a window mounted with `TestWindow::drawn_by` holds
  both, and a failed hold names the moved keys of each. A window with no renderer lists the keys it
  did. `flui_testing::raster_counters` lists the raster keys of a `RasterCounters` read elsewhere.
