### Added

- **`flui-foundation`**: `RasterPhases` and `PhaseTime`, a frame's raster CPU time split by step
  (`plan`, `record`, `lower`, `replay`, `blit`, `overlay`, `submit`, `present`), carried as
  `RasterCounters::phases`; a step the frame did not run is `PhaseTime::NotRun`, never 0
  (ADR-0459 §2).
- **`flui-engine`**: each step of a raster frame is an `info` span on the `flui.raster` target,
  inside a `frame` span naming the slot and the frame's epoch.
- **`flui-engine`**: the `tracy` feature sends each slot's GPU frame and pass times to a connected
  Tracy viewer as GPU zones on Vulkan, Direct3D 12 and OpenGL, and marks each presented frame
  (ADR-0459 §3). It builds nothing on wasm32.
- **`flui-runtime`**: the `frame telemetry` event carries the phases as `raster_plan_us` to
  `raster_present_us`, each absent when its step did not run; the devtools capture and its
  timeline carry them.
- **`flui-engine`**: `testing::arm_pass_scopes` and `testing::take_pass_times` time the frame-graph
  passes of a `HeadlessRenderer`'s captures; `testing::measure_warm_timestamp_readback` measures
  a slot's timestamp ring.

### Changed

- **`flui-engine`**: a slot's frame and pass timestamps share one ring, resolved and copied in
  command buffers of their own after the frame's work in the frame's submission (ADR-0459 §1). A
  pair with a stamp of 0, or an end not after its begin, publishes no time.

### Removed

- **`flui-engine`**: `device::PassTiming`, `HeadlessRenderer::set_pass_profiling` and
  `HeadlessRenderer::take_pass_timings`. Use `testing::arm_pass_scopes` and
  `testing::take_pass_times`.
