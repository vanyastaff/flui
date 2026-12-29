### Changed

- **`flui-engine`**: layers and path shadows under `Overlay`, `Luminosity` and the other modes that need what is
  under them are drawn in the pass around them, and share one copy of the page unless they lie on each other. A page of
  24 such layers takes one copy, in place of 24
  ([ADR-0429](/docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)).
