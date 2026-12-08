### Added

- **`flui-foundation`**: `RasterCounters` and `GpuWork`, what one frame's walk, recording,
  encoding and executor turn cost on the raster side: nodes entered, cull tests, chunks recorded,
  region passes, recording-cache hits, evictions and bytes, pipelines built on the frame path,
  glyph and texture atlas occupancy, the frame's inbox wait and raster CPU time, and the render
  passes, binds, draws, texture copies and clip masks it encoded. Summing two adds each count and
  keeps the higher of each level. The pipelines built and the recordings evicted are the GPU
  context's work since its previous delivered report, from any window: a frame that fails, is
  skipped or is not shown, or a scene drawn outside a frame, adds to the next report, and a frame
  presented again after a suboptimal present reports both passes.
- **`flui-runtime`**: `FrameSettlement::counters` carries the raster counters a queued frame
  settled with, `FrameSink::take_raster_counters` hands over those of a frame the sink presented
  inline, and `UiRuntime::latest_frame_snapshot` reads a presentation's newest recorded frame. The
  `flui.frame` `frame_telemetry` event carries every counter as a field of its own.
- **`flui-scheduler`**: `FrameSnapshot::raster` holds the counters of the frame it records, which
  `FrameClock::record_frame` and `record_frame_retaining_epochs` take; `FrameClock::latest_frame`
  reads the newest snapshot without allocating.
- **`flui-testing`**: `FrameReport::raster` and `FrameReport::gpu_time` hold the raster counters
  and GPU time of the frame a pump settled, and `FrameReport::record_snapshot` copies them from a
  `FrameSnapshot`. They are not baseline counts: `FrameReport::counters` lists none of them.
  `HeadlessHost::report_raster_counters` makes the headless sink report counters for the next
  frame it presents, as a sink over a raster backend does.
- **`flui-devtools`**: `ProducedFrame::raster`, and the timeline's produced-frame event carries
  each counter as an arg.
- **`flui-layer`**: `SceneVersion::retired_count`, how many nodes the lineage retired, so a
  cache keyed by node drops the entries of the nodes the version no longer holds once it grows;
  a retiring patch allocates nothing for it. Under the `testing` feature, `StampedTree` and `StampedNode` carry each
  boundary's `BoundaryStamp` beside the tree.

### Changed

- **`flui-scheduler`**: `FrameClock::record_frame` and `record_frame_retaining_epochs` take the
  frame's raster counters (`None` when its sink reported none) as their last argument.
- **`flui-layer`**: `LayerNode::with_boundary` (`testing` feature) returns a `StampedNode`.
- **`flui-engine`**: the per-pass GPU profiler is off by default, so a frame allocates no
  timestamp query set and maps no readback for it; `HeadlessRenderer::set_pass_profiling` arms it,
  and `HeadlessRenderer::take_pass_timings` answers only frames drawn while it was armed. A disarm
  drops the timings not yet taken.

### Removed

- **`flui-layer`**: `LayerNode::boundary()` (`testing` feature); a boundary's stamp is read from
  its tree with `StampedTree::stamp`.
- **`flui-engine`**: `GpuContext::take_pass_timings` left the public API: only a
  `HeadlessRenderer` arms the profiler, and it reads the timings itself.

### Fixed

- **`flui-engine`**: a sweep gradient over a sector that starts past zero gives an angle before
  its start `t < 0` and one past its end `t > 1`, which the tile mode clamps, repeats, mirrors or
  leaves out, instead of wrapping the angle round to the sector's far end.
- **`flui-engine`**: a `Plus` layer composited into a float target (`Rgba16Float` and the other
  float formats) keeps a colour sum above `1.0`, as extended-range output needs; alpha stays
  clamped, and a unit-range target clamps as before.
- **`flui-engine`**: a path drawn as a supersampled tile is charged to the frame's recording
  budget once, when it is recorded. Its replay charged its vertices and indices again, so a frame
  recorded within the budget could fail with `PreparedResourceLimit` when it was drawn.
- **`flui-engine`**: a critical memory reclaim, and the reclaim when every window is hidden, hand
  the filter transients and clip masks an unwound frame left back to the layer texture pool before
  they trim it, so the pool keeps none of them as idle textures.
