### Changed

- **`flui-engine`**: layers that share no pixel draw their contents into one target whatever is drawn between them, so
  cards that fade or blend, each over a ground of its own, cost one pass for all of their contents in place of one each
  ([ADR-0429](/docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  §4).
