### Fixed

- **`flui-engine`**: an image with an odd side shown smaller at `FilterQuality::Medium` or `High` averages every texel
  of it. The mip levels of such an image skipped a part of its texels, so fine lines came out uneven.

### Changed

- **`flui-engine`**: a large translucent image, and one past the device's texture side, is uploaded in bands of 256 KB,
  with no copy of it in memory but the one the queue takes; 24 such images of a megapixel take 70 ms of processor time,
  not 91.
- **`flui-engine`**: a decoded image without an HDR range or a gain map, drawn at `Medium` or `High` from a texture of
  its own, takes whole cells of 16 texels, so its texture grows by up to 15 columns and rows and is uploaded in bands
  too.
