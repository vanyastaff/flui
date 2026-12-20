### Added

- `flui-layer`: `SurfaceBufferKey` and `ExternalSurface::with_buffer_key` for caching external GPU surface imports across buffer-pool cycles, per-device `SurfaceAccess::mark_sampled_on` and `refuse_on`, `SurfaceMemory::IoSurface` (`IoSurface`, macOS and iOS) and `SurfaceMemory::AndroidHardwareBuffer` (`AndroidHardwareBuffer`, Android) (ADR-0444 §7).
- `flui-engine`: bounded external-surface GPU import caching by `(TextureId, SurfaceBufferKey)` integrated with `MemoryLedger`, once-per-device refusal logging reset on device rebuild, Metal `IOSurface` and Android Vulkan `AHardwareBuffer` external surface imports, and Windows Direct3D 12 DXGI shared handle readback verification.
