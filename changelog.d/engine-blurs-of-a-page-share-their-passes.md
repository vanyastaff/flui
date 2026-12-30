### Changed

- **`flui-engine`**: the blurred layers a pass shows are blurred together, so 24 blurred cards take 5 render passes in
  place of 121 ([ADR-0429](/docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  §4).
