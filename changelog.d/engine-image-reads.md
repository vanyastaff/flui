### Changed

- **`flui-engine`**: an image of bytes is premultiplied as it is uploaded and interpolated by the GPU's
  sampler, translucent or opaque: one fetch a pixel at `FilterQuality::Low` where the shader loaded
  four texels, one or two at `Medium` for an even scale where it loaded up to thirty-two, and nine
  for the cubic of `High` where it loaded sixteen
  ([ADR-0501](/docs/adr/ADR-0501-an-image-is-premultiplied-as-it-is-uploaded-and-the-sampler-reads-the-levels-and-texels-the-host-names.md)).
- **`flui-engine`**: a colour filter given to `Canvas::draw_image_filtered`, `DecorationImage` or an
  image widget reads the interpolated colour of the image, once a pixel, as a `ColorFilter` layer
  over the image does. It ran on each texel before they were interpolated, so a filter that changes
  alpha, a gamma filter or a non-linear blend mode drew other colours along translucent edges than
  the layer.
- **`flui-engine`**: a gain map and the tone map of an HDR image apply to the interpolated colour of an
  image draw, once a pixel, and no longer to each of the four to thirty-two texels it was weighed from.
  Between two texels under a steep gain map, and beside an HDR highlight on a window with no headroom,
  the colour differs from before; at an image's own size it is the same.
- **`flui-engine`**: the shaders that read an image build in less time, which a Direct3D 12 process
  spends at every start.

### Fixed

- **`flui-engine`**: a minified crop, sprite or nine-slice part of an image whose sides are not
  powers of two took a share of the texels beside it through the image's mip chain, where the
  engine generates it.
- **`flui-engine`**: an image magnified at `FilterQuality::High` keeps an HDR highlight and a colour
  outside sRGB on a window that shows them, where the cubic cut both to `0..=1`.
