### Added

- `flui-engine`: cached path meshes with at least `256` vertices hit on two consecutive draw ticks promote to GPU-resident position and index buffers owned by `CachedPath` (charged to `MemoryLedger`'s `Cache` class) and draw through the instanced shape pipeline with 40-byte `ResidentMeshDraw` instances (`[6xf32 affine + 4xf32 colour]`), checking placement generations on `RecordingCache` splice and falling back to baked CPU vertices if GPU buffers are absent at flush (ADR-0466).
- `flui-foundation`, `flui-engine`, `flui-runtime`, `flui-testing`, `flui-devtools`: `GpuWork::uploaded_bytes` reports the bytes written to GPU buffers per frame (pooled vertex/index/instance buffers, uniform rings, and newly promoted resident path meshes).
