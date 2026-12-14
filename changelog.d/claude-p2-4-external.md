### Added

- **`flui-layer`**: a producer lends a frame that is already on a GPU with
  `TextureRegistration::submit_surface(ExternalSurface)`. The surface names its size, its
  `SurfaceFormat` (`Rgba8`, `Bgra8`, or two-plane `Nv12` with a `YuvColor` of BT.601, BT.709 or
  BT.2020 at limited or full range) and its `SurfaceMemory`, and its `ended` callback is told
  once what became of it: `SurfaceEnd::Sampled` when a device imported it and the GPU has run
  every frame that sampled it, `Unused` when no device took it (a newer frame replaced it, or its
  texture was retired), or `Refused` with a `SurfaceRefusal`
  ([ADR-0440](/docs/adr/ADR-0440-an-external-surface-is-lent-for-one-access-that-ends-when-the-gpu-has-run-the-frames-that-sampled-it.md)).
- **`flui-engine`**: a lent surface is sampled in place, with no write to the queue, and an
  NV12 surface is converted to RGB in the fragment that samples it. A Linux DMA-BUF
  (`SurfaceMemory::DmaBuf`) is imported on a Vulkan device that has
  `VK_EXT_image_drm_format_modifier`; on any other device or memory the surface is refused as
  `SurfaceRefusal::Unsupported` and the producer submits a CPU frame
  ([what is left](/docs/gaps.md#a-lent-gpu-surface-is-imported-only-from-a-linux-dma-buf-which-no-test-has-sampled)).

### Changed

- **`flui-layer`**: `TextureUpdates` carries `surfaces` beside `frames`, and
  `TextureUpdates::changed` names every texture an update touches. A host that reads `frames`
  alone misses a texture whose newest frame is a surface.
