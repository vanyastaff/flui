### Changed

- **`flui-engine`**: most solid anti-aliased strokes of a path are smoothed by the share of each
  pixel they cover, in 256 levels at one sample, as fills are, and a frame of fills, strokes and
  dashes opens no four-sample pass. A stroke keeps its place and its width below a pixel, where it was
  widened to a pixel and faded. So are the strokes of circles, ovals and arcs, dashed and bevelled
  strokes of rectangles, and rings thinner than a pixel. The dashes of a circle begin at its
  rightmost point, as in SVG, where they began at its leftmost. Drawn as before: strokes with a
  gradient or an image, aliased ones, those whose paint sets `Paint::shares_edges`, those in the modes
  outside `SrcOver`, `DstOver`, `SrcAtop`, `DstOut` and `Xor`, and all the strokes of a frame drawn from
  triangles because it has too many edges
  ([ADR-0517](/docs/adr/ADR-0517-a-paths-solid-stroke-is-the-tiles-of-its-outline.md)).
- **`flui-engine`**: a solid stroke of a rectangle is one instance where its sides fit to one width, and rows of
  bordered rectangles are one draw, where each border was cut into triangles in each frame.
