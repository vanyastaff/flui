### Added

- **`flui-painting`**: `Paint::shares_edges` (`Paint::with_shared_edges`,
  `PaintBuilder::shares_edges`) says that a filled path shares an edge with the fills beside it, the
  slices of a chart or the regions of a map, and is to be drawn so that no line of the background
  shows between them
  ([ADR-0512](/docs/adr/ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)).

### Changed

- **`flui-engine`**: a solid anti-aliased fill of a path is smoothed by the share of each pixel it
  covers, in 256 levels at one sample, where it had the five levels of four samples. It is cut once
  for its shape and scale: a fill that moves, turns or zooms inside a scale of two uploads 40
  bytes, and copies of one shape at different places are one draw. Two such fills that share an
  edge now show a line of the background along it unless their paint sets `Paint::shares_edges`.
  Strokes, gradients over a path and fills in the modes outside `SrcOver`, `DstOver`, `SrcAtop`,
  `DstOut` and `Xor` are drawn as before
  ([ADR-0512](/docs/adr/ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)).
