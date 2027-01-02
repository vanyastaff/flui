### Added

- **`flui-foundation`**: `GpuFault` (`OutOfMemory`, `Validation`, `Internal`), the kind of error
  the GPU raised for a frame's work.
- **`flui-engine`**: `Error::Gpu { fault, message }`, the outcome of a frame whose work the GPU
  refused; `Error::GpuFaultPersists { fault, rebuilds }`, held for the host once a run of refused
  frames outlasts two device rebuilds; `Error::GpuErrorHandlerReplaced`, the outcome of every frame
  of a renderer whose device another renderer took the error handler of; `RasterOutcome::fault`;
  `RasterBackend::take_unwound_fault`, which answers `None` unless an implementation keeps a
  record of its device's errors; `testing::measure_frame_error_window`,
  `ScriptedAnswer::PanicAfterFault`, `ScriptedSlots::panic_in_next_lose_device` and
  `panic_in_next_take_unwound_fault`, and `FramePainter::beside` and `SurfaceBlitter::beside`, a
  second renderer on a device that shares the first's record of its errors
  ([ADR-0460](/docs/adr/ADR-0460-a-frames-gpu-errors-reach-its-outcome-and-one-classification-and-one-owner-of-owed-damage-decide-the-retry.md)).
- **`flui-runtime`**: `FrameFailureKind::GpuFault { fault }`, reported for every frame whose
  settlement or inline verdict carries a fault; `FrameSettlement::fault` and
  `FrameSink::take_gpu_fault` carry it from the raster side.
- **`flui-testing`**: `UnshownFrame::GpuFault`, a frame the headless host's sink answers as
  refused by the GPU, which the UI runtime reports as a `GpuFault`.
- **`flui-protocol`**: the `gpu_fault` log kind, its site the fault's name; the protocol is 0.51.

### Changed

- **`flui-engine`**: a frame learns of the GPU errors its own work raised, its uploads and the
  painter built for it included. An out-of-memory, validation or internal error wgpu raises on the
  frame's thread fails the frame before it commits: nothing is presented, the painter and the
  slot's external textures are let go (and, out of memory, the caches `Critical` pressure
  releases), and the frame settles `Retry`; a second such draw in a row settles `Failed` and a
  third `DeviceLost`, which rebuilds the device. A draw that presents nothing neither breaks nor
  extends the run. Once two rebuilds did not end the run, each refused frame settles `Failed` and
  the device is kept. Before, such an error was logged and the frame settled `Presented`. Metal's
  command-buffer execution errors and the errors of a browser's WebGPU still reach no frame;
  WebGL2 reports them as native backends do.
- **`flui-engine`**: every frame that settles `DeviceLost` now marks the device lost, so the
  executor rebuilds it: a frame refused with `Error::DeviceLost` before anything marked the loss
  restamps its slot and is drawn again on a new device, where before it settled `DeviceLost` with
  no rebuild.
- **`flui-engine`**: `RasterBackend::lose_device` is a required method: an implementation outside
  the crate marks its device lost there, so `is_device_lost` answers `true` until a replacement is
  installed.
- **`flui-engine`**: a frame that is not shown owes its next frame a full repaint with the reason
  it was owed, a damage-off frame included; a full repaint marked while a frame runs is no longer
  lost when that frame commits.

### Removed

- **`flui-engine`**: `Recoverability` and `Error::recoverability`; the `FrameStatus` a frame
  settles with is the one classification of an error.
