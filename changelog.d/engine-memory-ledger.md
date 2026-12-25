### Added

- **`flui-engine`**: `GpuContext::set_memory_budget` and `HeadlessRenderer::set_memory_budget`
  set the bytes the engine keeps, and `GpuContext::memory()` and `HeadlessRenderer::memory()`
  read what it holds at any time; `HeadlessRenderer::reclaim` passes a memory-pressure notice to
  a headless renderer
  ([ADR-0461](/docs/adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)).
- **`flui-foundation`**: `EngineMemory` reports the engine's pinned, cache, transient and
  retained bytes, its budget, how far a frame ran over it and the bytes of each
  `MemoryHolderKind`; `RasterCounters::memory` carries it with each frame, a skipped frame's
  included.
- **`flui-runtime`**, **`flui-devtools`**: the `flui.frame` trace event, the devtools capture and
  the Chrome trace carry each holder's bytes and the overrun.

### Changed

- **`flui-engine`**: every cache, pool and atlas, a window's retained images and the offscreen
  slots' targets included, is counted by one memory ledger and evicted by one order, oldest draw
  first, under one budget over all of it: the larger of twelve images of each shown window and what
  the device can spare (512 MiB on a card with memory of its own, 128 MiB in an Android or iOS
  application, 256 MiB elsewhere). Entries age by draws, which windows drawn in one turn share, and
  the memory pass runs once a turn after every window drew. A float (`Rgba16Float`) image is charged
  at eight bytes a pixel. A frame's foreground attachments past four budgets are refused with
  `PreparedResourceLimit`; the kind of the device does not move that limit, 1 GiB at the least
  where the application sets no budget.
- **`flui-engine`**: memory pressure frees by class: `Moderate` the reuse pools and the caches
  down to half the budget, `Critical` every pool and cache and each window's spare image once;
  a shown window keeps the image it presents. Until a `Moderate` notice, or 120 draws with no new
  `Critical`, the idle release drops the spares again; a window that draws on reuses one
  candidate rather than making one a frame. A
  frame out of GPU memory frees the same through the ledger's order once.
- **`flui-native`**: Android's `TRIM_MEMORY_BACKGROUND` and `TRIM_MEMORY_MODERATE` are `Critical`
  pressure, as AOSP's renderer treats them.

### Removed

- **`flui-foundation`**: `RasterCounters::recording_cache_bytes`; the recording cache's bytes are
  the `Recordings` holder of `RasterCounters::memory`.
