### Changed

- **`flui-engine`**: different pictures of up to 256 texels a side drawn at `FilterQuality::Medium` or `High` share one
  texture with their mip levels and are drawn by one call, as at `Low`; those of an odd side are nearer to the mean of
  their texels.
