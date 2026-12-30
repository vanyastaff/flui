### Changed

- **`flui-engine`**: a box, a path, a gradient, an image or a mesh drawn under `Overlay`, `Darken`, `Luminosity` and the
  other modes that read what is under them is drawn as a layer of its own, which shares its passes and one copy of
  the page with those around it. So is a fill by an image, a program or a mesh gradient, and one of vertices with a
  shader, under `Multiply`
  ([ADR-0429](/docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md) §4).
  The edges of a path under such a mode are smoothed by the area it covers, as under `SrcOver`.

### Fixed

- **`flui-engine`**: what is recorded inside layers counts toward the bound on what one frame records. The count began
  anew at the end of each layer, so a frame of many layers could record past the bound.
