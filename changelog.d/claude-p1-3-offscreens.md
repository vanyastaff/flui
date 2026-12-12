### Changed

- **`flui-engine`**: a frame's layer offscreens (`saveLayer` and opacity layers) with their
  colour-matrix, mode and gamma filter chains, the foreground of a shape drawn with an advanced
  blend, and backdrop filters with their group snapshots lower onto the frame's one render graph
  before replay, beside image filters and path shadows. Their textures alias with every other
  offscreen stage of the frame: a layer over a backdrop blur and an image filter binds 55 688
  bytes where it held 66 504 before, and a layer's filter chain of any length binds two textures
  of its size
  ([ADR-0429](/docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)).
