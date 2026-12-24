### Changed

- **`flui-engine`**: a path filled or stroked with a linear, radial or sweep gradient is smoothed by the
  share of each pixel it covers, in 256 levels at one sample, as one in a colour is, and no longer opens a
  four-sample pass. Moved, turned or recoloured it uploads 40 bytes and its stops, and copies of a shape,
  each in a gradient of its own, are one draw. Drawn as before: gradients in a mode other than `SrcOver`,
  images and fragment programs over a path
  ([ADR-0521](/docs/adr/ADR-0521-a-path-in-a-gradient-is-an-instance-that-names-the-gradients-header.md)).
