### Added

- **`flui-engine`**, **`flui-app`**, **`flui-protocol`** (`0.52`), **`flui-foundation`**:
  `DebugOverlays` (`DAMAGE`, `RECORDED`, `LAYER_BOUNDS`), `AppConfig::debug_overlays`,
  `RasterBackend::set_debug_overlays` and the `overlay.set_debug_overlays` development agent
  command draw post-composition debug overlays after the closing GPU timestamp without perturbing
  `RetainedTarget`, `GpuWork`, frame damage or GPU frame time
  ([ADR-0459](/docs/adr/ADR-0459-flui-engine-measures-a-frame-through-one-timestamp-ring-one-phase-record-and-overlays-drawn-after-composition.md)).
