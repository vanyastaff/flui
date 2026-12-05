### Added

- `flui_engine::prelude` re-exporting the primary embedder types and traits.
- `FontReset` enum (`Keep`, `Reset`) for lent immediate renders.
- `Debug` implementations for `GpuContext`, `HeadlessRenderer`, `FramePainter`, `SurfaceBlitter`,
  `PathCache`, and `TessellationKey`, removing the crate-wide `missing_debug_implementations`
  suppression.
- `Hash`, `PartialOrd`, `Ord`, `PartialEq`, `Eq`, `Display`, and `const fn` on value types and
  pure public getters/builders across `flui-engine`.

### Changed

- `flui_engine::EngineError` and `EngineResult<T>` are renamed to `flui_engine::Error` and
  `flui_engine::Result<T, E = Error>`, with lowercase `Display` messages.
- `PresentDisposition` is renamed to `PresentOutcome` (`was_shown` -> `is_presented`),
  `TurnOutcome` to `StepOutcome` (`RasterExecutor::turn` -> `step`),
  `RasterExecutor::shut_down` and `ExecutorHandle::shut_down` to `shutdown`, `SlotRecord` to
  `SlotStatus` (`RasterSender::record` -> `slot_status`), `DeviceAnswered` to `DeviceWaker`
  (`notify` -> `wake`), `DeviceTicket` to `DeviceRequestId`, `SurfaceHold` to `SurfaceState`
  (`Held` -> `Attached`, `Wanted` -> `NeedsRestore`, `Refused` -> `Rejected`, and
  `SlotSurface::hold` -> `state`), `SlotSize::newest` to `latest`, `GpuBootstrap` to
  `BootstrappedGpu`, `GpuProbe` to `ProbeOutput`, `OffscreenRenderer` to `SurfaceBlitter`, and
  `WgpuPainter` to `FramePainter`.
- `RasterBackend::device_lost`, `requests_devices`, `set_latency`, and `render_lent` are renamed
  to `is_device_lost`, `can_request_devices`, `set_frame_latency`, and `render_immediate` (taking
  `FontReset`); `ScriptedSlots::rebuilds_take` and `time_frame` are renamed to
  `set_rebuild_duration` and `push_gpu_time`.
- `SlotConfig` fields are renamed to `surface_color`, `display_color`, and `frame_latency`, with
  orthogonal `with_visibility`, `with_surface_color`, `with_display_color`, and
  `with_frame_latency` builders; `SlotChange::{Shown, Color, Latency}` are renamed to
  `Visibility`, `DisplayColor`, and `FrameLatency`; `ExternalTextureError` variants drop the
  repeated `Texture` noun.
- Benchmark and test-only re-exports (`FramePainter`, `FrameEncoder`, `SurfaceBlitter`,
  `PathCache`, `TessellationKey`, `ExternalTexture*`) move from the crate root into
  `flui_engine::testing`.
