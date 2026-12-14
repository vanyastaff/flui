### Fixed
- `flui-engine`: skip unused 1x target and downsample work admission on the bilinear fast path of `render_ssaa_path` inside filter attachments.
- `flui-engine`: share one nearest-neighbour sampler and fullscreen quad vertex buffer across `SurfaceBlitter` formats and pipeline kinds, and promote slot-1 bind-group hits in identity blits.
- `flui-engine`: remove drifting `total_allocated` and `total_memory_bytes` counters from `TexturePoolInner` when `PooledTexture` handles are dropped without `release`.
