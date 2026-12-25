### Changed

- **`flui-engine`**: a paint whose shader is an image (`Shader::Image`), on a shape, a path or a textured
  mesh, reads it through the GPU's sampler, which repeats and mirrors it by its address modes: one fetch a
  pixel at `FilterQuality::Low` where the shader loaded four texels, one or two a point at `Medium` for up
  to thirty-two, nine for the cubic of `High` for sixteen. Its gain map and tone map apply to the
  interpolated colour, as an image draw's do
  ([ADR-0501](/docs/adr/ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)).
- **`flui-engine`**: an image shader tiled by `TileMode::Decal` ends softly on both sides of the image's
  edge, over one texel of the level it reads or the reach of the cubic, where it was cut on the edge; at
  `FilterQuality::None` the cut stays.

### Fixed

- **`flui-engine`**: an image shader magnified at `FilterQuality::High` keeps an HDR highlight and a colour
  outside sRGB on a window that shows them, where the cubic cut both to `0..=1`.
