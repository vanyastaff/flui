### Added

- **`flui-app`**, **`flui-engine`**: `AppConfig::memory_budget`, `RasterCommand::SetMemoryBudget` and `RasterBackend::set_memory_budget` wire an application's explicit GPU cache and transient byte ceiling through the inline, threaded, headless and web raster hosts to `GpuContext::set_memory_budget` ([ADR-0461](/docs/adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)).
- **`flui-foundation`**, **`flui-engine`**, **`flui-devtools`**: `GpuWork::bind_group_creations` reports per-frame GPU bind-group allocations beside `GpuWork::texture_creations` across frame telemetry, testing reports and devtools timelines.

### Changed

- **`flui-engine`**: `GpuReplay` packs all gradient-stop ramps of a frame into one transient `Rgba32Float` texture and binds segment clip tables and tessellation clip uniforms with dynamic offsets, eliminating per-segment ramp textures and per-frame clip bind-group allocations on warm frames.

### Fixed

- **`flui-engine`**: same-size CPU external texture updates write into the existing GPU texture in place and reuse cached external bind groups across frames instead of recreating textures and bind groups on every video frame.
- **`flui-engine`**: `TextureCache` checks `MemoryLedger::admit` before creating GPU textures and releases individually emptied `2048x2048` atlas pages in `O(N log N)` eviction without waiting for every atlas page to empty ([ADR-0461](/docs/adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)).
