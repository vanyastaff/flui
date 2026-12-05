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
  `TurnOutcome` to `StepOutcome` (`RasterExecutor::turn` -> `step`), `SlotRecord` to `SlotStatus`
  (`RasterSender::record` -> `slot_status`), `DeviceAnswered` to `DeviceWaker`, `DeviceTicket` to
  `DeviceRequestId`, `SurfaceHold` to `SurfaceState`, `SlotSize::newest` to `latest`,
  `GpuBootstrap` to `BootstrappedGpu`, `GpuProbe` to `ProbeOutput`, `OffscreenRenderer` to
  `SurfaceBlitter`, and `WgpuPainter` to `FramePainter`.
- `RasterBackend::device_lost`, `requests_devices`, and `render_lent` are renamed to
  `is_device_lost`, `can_request_devices`, and `render_immediate` (taking `FontReset`).
- `SlotConfig::{visibility, color, latency}` are renamed to `with_visibility`, `with_color`, and
  `with_latency`; `SlotChange::{Shown, Color}` are renamed to `Visibility` and `DisplayColor`;
  `ExternalTextureError` variants drop the repeated `Texture` noun.
- Benchmark and test-only re-exports (`FramePainter`, `FrameEncoder`, `SurfaceBlitter`,
  `PathCache`, `TessellationKey`, `ExternalTexture*`) move from the crate root into
  `flui_engine::testing`.
