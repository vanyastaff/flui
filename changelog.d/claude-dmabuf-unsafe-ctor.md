### Changed

- `DmaBuf::new` in `flui-layer` is now `unsafe`. The engine hands each plane's
  descriptor, offset and stride, and the modifier, to the Vulkan driver's
  DMA-BUF import as they are, so safe code could pass any file or layout to it.
  A caller now promises that each `fd` is a DMA-BUF and that the modifier,
  offset and stride describe the plane's layout in it.
