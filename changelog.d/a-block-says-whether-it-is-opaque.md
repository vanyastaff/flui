### Added

- **`flui-painting`**: `Ktx2Image::is_opaque` says whether every texel of a `KTX2` image is opaque, read
  from its blocks as the container is parsed.

### Changed

- **`flui-engine`**: an opaque photograph in `BC3`, `BC7`, `ETC2` RGBA or `ASTC` is read by the GPU's
  sampler, and so is a translucent image of half floats and a translucent `KTX2` image of plain pixels:
  one fetch a pixel at `FilterQuality::Low` in place of four loads, one to eight at `Medium` in place of
  up to thirty-two, nine at `High` in place of sixteen. Only blocks that hold a translucent texel are
  still weighed texel by texel
  ([ADR-0501](/docs/adr/ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)).

### Fixed

- **`flui-painting`**: an `ASTC` block that breaks the format decodes to magenta, as the format asks, where
  it stopped the process with a panic.
