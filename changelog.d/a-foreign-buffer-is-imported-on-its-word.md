### Changed

- `DmaBuf::new` in `flui-layer` and `LayerSurface::from_composition` in `flui-platform` are now `unsafe`.
  Both hand what they are given to a graphics driver that need not check it: the caller promises that the
  descriptors are DMA-BUFs laid out as stated, and that the handle is of a DirectComposition surface.
