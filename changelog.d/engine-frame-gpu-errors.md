### Added

- **`flui-foundation`**: `GpuFault` (`OutOfMemory`, `Validation`, `Internal`), the kind of error
  the GPU raised for a frame's work.
- **`flui-engine`**: `Error::Gpu { fault, message }`, the outcome of a frame whose work the GPU
  refused; `FrameOutcome::fault`; `RasterBackend::lose_device` and
  `RasterBackend::take_unwound_fault`, which an implementation outside the crate now provides;
  `testing::measure_frame_error_window` and `ScriptedAnswer::PanicAfterFault`
  ([ADR-0460](/docs/adr/ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)).
- **`flui-runtime`**: `FrameFailureKind::GpuFault { fault }`, reported for every frame whose
  settlement or inline verdict carries a fault; `FrameSettlement::fault` and
  `FrameSink::take_gpu_fault` carry it from the raster side.
- **`flui-protocol`**: the `gpu_fault` log kind, its site the fault's name; the protocol is 0.51.

### Changed

- **`flui-engine`**: a frame learns of the GPU errors its own work raised. An out-of-memory,
  validation or internal error wgpu raises on the frame's thread fails the frame before it
  commits: nothing is presented, the painter and the slot's external textures are let go (and,
  out of memory, the caches `Critical` pressure releases), and the frame settles `Retry`; a second
  such frame in a row settles `Failed` and a third `DeviceLost`, which rebuilds the device. Before,
  such an error was logged and the frame settled `Presented`. Metal's command-buffer execution
  errors and every error in a browser still reach no frame.
- **`flui-engine`**: a frame that is not shown owes its next frame a full repaint with the reason
  it was owed, a damage-off frame included; a full repaint marked while a frame runs is no longer
  lost when that frame commits.

### Removed

- **`flui-engine`**: `Recoverability` and `Error::recoverability`; the `FrameStatus` a frame
  settles with is the one classification of an error.
