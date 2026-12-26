### Changed
- `flui-engine`: consolidate 3 hand-rolled small bounded LRU caches (`SurfaceBlitter` identity & transform bind groups, the kept targets of 3D scenes) onto a shared stack-allocated `SmallLru<K, V, N>` and remove redundant `Arc` wrappers and duplicated `FullscreenVertex` layouts in `SurfaceBlitter`.
- `flui-engine`: centralize `noop_device` and `noop_device_and_queue` test helpers in `tests::support`.

