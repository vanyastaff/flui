### Changed

- `flui-engine`: decomposed `GpuReplay` into focused `EarlyZState`, `GradientStopPool`, and `ImageBindGroupCache` domain substates owning their own scratch arenas, epoch invalidation, frame-end truncation, and memory-pressure reclaim transitions.
