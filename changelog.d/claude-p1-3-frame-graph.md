### Changed

- **`flui-engine`**: a frame's image filters and path shadows, nested ones included, are scheduled
  on one render graph built before the frame is drawn, so their intermediate textures share GPU
  memory across stages and filters: a chain of a filter's input, a blur, a dilation and a colour
  matrix binds two textures of its size where it held three, and a second chain of that size binds
  none more
  ([ADR-0429](/docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)).
