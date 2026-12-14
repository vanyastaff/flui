### Changed
- `flui-engine`: consolidate 4 hand-rolled small bounded LRU caches (`SurfaceBlitter` identity & transform bind groups, Early-Z depth attachments, `Scene3d` `AttachmentCache`) onto a shared stack-allocated `SmallLru<K, V, N>` and remove redundant `Arc` wrappers and duplicated `FullscreenVertex` layouts in `SurfaceBlitter`.
- `flui-engine`: unify memory-pressure and hidden-window reclaim ownership behind `GpuResources::reclaim(ReclaimMode, ...)`, `BufferPool::reclaim`, and `DrawBatcher::reclaim`, removing duplicated choreography in `FramePainter`.
- `flui-engine`: centralize `noop_device` and `noop_device_and_queue` test helpers in `tests::support`.

