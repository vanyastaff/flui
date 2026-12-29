### Added

- **`flui-painting`**, **`flui-engine`**: a `FragmentProgram` calls `flui_image_grad(slot, uv, ddx, ddy)` to
  say how far a coordinate of its own moves from one pixel to the next, and `flui_uv_dx()` and
  `flui_uv_dy()` for how far `uv` does.

### Changed

- **`flui-engine`**: `flui_image` reads an image of `FilterQuality::Medium` or `High` as an `ImageShader`
  paint does, averaged over the pixel where it is minified. It took the texels of the full image, which
  shimmered. A program that enlarges a part of an image or reads a table by a value at those qualities
  names its steps by `flui_image_grad`.
- **`flui-engine`**: a fragment program and an image shader hold one texture for an image they read at one
  quality, where they held two.
