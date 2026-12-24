### Changed

- **`flui-engine`**: a path filled or stroked with a linear, radial or sweep gradient is smoothed by the
  share of each pixel it covers, in 256 levels at one sample, as one in a colour is, and opens no
  four-sample pass. Moved, turned or recoloured it uploads 40 bytes and its stops, and copies of a shape,
  each in a gradient of its own, are one draw. Two such fills that share an edge, the slices of a chart,
  now show a line of the background along it unless their paint sets `Paint::shares_edges`. Drawn as
  before, at four samples: gradients in a mode other than `SrcOver`, aliased paths, paths under a shear
  past 0.58, those whose paint sets `Paint::shares_edges`, images and fragment programs over a path, and
  all the paths of a frame that draws so many edges that a four-sample pass is cheaper
  ([ADR-0522](/docs/adr/ADR-0522-a-path-in-a-gradient-is-an-instance-that-names-the-gradients-header.md)).
