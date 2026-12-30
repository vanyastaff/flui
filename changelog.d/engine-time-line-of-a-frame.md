### Added

- **`flui-foundation`**: `FrameTiming`, when each step of a frame ran on the raster CPU (`RasterSteps`, `StepSpan`,
  `RasterStep`) and when each of its render passes ran on the GPU (`GpuPassTimes`, `GpuPassTime`), by the frame's epoch
  (ADR-0459 §5).
- **`flui-engine`**: `SlotChange::TimeLine` asks a slot for the time line of its frames and `RasterSender::drain_timings`
  reads it, in every build; a slot nobody asked keeps none. `RasterBackend` has `time_frames` and `take_timing`, which
  answer nothing unless a backend implements them.

### Changed

- **`flui-engine`**: `testing::take_pass_times` returns `flui_foundation::GpuPassTime`, with the pass's begin and end, and
  tells every pass of a frame by its name.
- **`flui-engine`**: with the `tracy` feature a slot's GPU context shows zones for passes of every kind, each by its
  name; it showed only those of blurs, colour tables, filters, path shadows and 3D scenes.
