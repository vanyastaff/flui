### Changed

- `DmaBuf::new` in `flui-layer` is now `unsafe`. The engine hands the descriptors and the layout to the
  Vulkan driver as they are, so safe code could name any file or a plane past the end of its buffer. A caller
  now promises DMA-BUFs laid out as stated.
