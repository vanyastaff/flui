### Changed

- **`flui-engine`**: different pictures of up to 256 texels a side drawn at `FilterQuality::Medium` or `High` share one
  texture with their mip levels and are drawn by one call, as at `Low`; a whole one of an odd side shown smaller is nearer
  to the mean of its texels.
