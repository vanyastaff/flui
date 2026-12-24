### Added

- **`flui-painting`**: `Paint::shares_edges` (`Paint::with_shared_edges`,
  `PaintBuilder::shares_edges`) says that a filled path shares an edge with the fills beside it, the
  slices of a chart or the regions of a map, and is to be drawn so that no line of the background
  shows between them
  ([ADR-0512](/docs/adr/ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)).

### Changed

- **`flui-engine`**: most solid anti-aliased fills of a path are smoothed by the share of each
  pixel they cover, in 256 levels at one sample, where they had the five levels of four samples.
  Such a fill is cut once for its shape and scale: moved, turned or zoomed inside a scale of two it
  uploads 40 bytes, and copies of one shape at different places are one draw. Two such fills that
  share an edge now show a line of the background along it unless their paint sets
  `Paint::shares_edges`. Drawn as before: strokes, gradients and images over a path, masked fills,
  fills in the modes outside `SrcOver`, `DstOver`, `SrcAtop`, `DstOut` and `Xor`, fills with many
  edges for their size such as a letter drawn as a path, and fills under a shear past 0.58
  ([ADR-0512](/docs/adr/ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)).
