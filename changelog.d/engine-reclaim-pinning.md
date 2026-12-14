### Fixed
- `flui-engine`: drop cached glyph, external, and clip bind groups and shrink scratch buffers in `GpuReplay::reclaim` so memory-pressure reclaim does not leave old glyph atlas pages, external textures, or clip masks pinned in VRAM.
- `flui-engine`: clear `needs_recall_before_write` and shrink empty bucket vectors when `BufferPool::evict_over_budget(0)` replaces its `StagingBelt`.
