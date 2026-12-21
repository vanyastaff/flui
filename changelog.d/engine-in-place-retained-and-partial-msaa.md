### Added

- `GpuWork::copied_bytes` and `GpuWork::resolved_bytes` count bytes copied between textures and bytes resolved by multisample passes per frame, excluding the presentation blit into the swapchain surface (ADR-0464 §3).

### Changed

- `flui-engine` now holds one retained image per window slot and draws retained frames into it in place inside the frame's single submission, clearing validity immediately before submission and restoring it only on a clean error-scope verdict (ADR-0464 §1, §2).
- Partial frames whose pass draws tessellated edges now open a four-sample attachment sized to the damage rect rounded up to 64 px, clear directly on the rect's first pass without a seed copy, resolve into a matching pool scratch, and copy only the damage rect into the retained image (ADR-0454 §3, ADR-0464 §4).
