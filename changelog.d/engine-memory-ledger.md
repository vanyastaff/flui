### Added

- **`flui-engine`**: `GpuContext::set_memory_budget` and `HeadlessRenderer::set_memory_budget`
  set the bytes the engine keeps for reuse, and `GpuContext::memory()` and
  `HeadlessRenderer::memory()` read what it holds at any time
  ([ADR-0461](/docs/adr/ADR-0461-flui-engines-memory-has-one-ledger-one-ceiling-and-one-maintenance-pass.md)).
- **`flui-foundation`**: `EngineMemory` reports the engine's pinned, cache, transient and
  retained bytes, its budget and the bytes of each `MemoryHolderKind`; `RasterCounters::memory`
  carries it with each frame.

### Changed

- **`flui-engine`**: every cache, pool and atlas, a window's retained image included, is charged
  to one memory ledger and evicted by one order, oldest draw first, under one budget: the larger
  of 256 MiB and twelve images of each shown window. Entries age by draws, which windows drawn in
  one turn share. A float (`Rgba16Float`) image is charged at eight bytes a pixel.
- **`flui-engine`**: memory pressure frees by class: `Moderate` the reuse pools and the caches
  down to half the budget, `Critical` every pool and cache and each window's spare image, and both
  images of a hidden window; a shown window keeps the image it presents.

### Removed

- **`flui-foundation`**: `RasterCounters::recording_cache_bytes`; the recording cache's bytes are
  the `Recordings` holder of `RasterCounters::memory`.
