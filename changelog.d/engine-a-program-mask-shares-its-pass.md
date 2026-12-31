### Changed

- **`flui-engine`**: a layer that a fragment program masks shares its target and its pass with the layers around it, and
  so does one under a mode that reads what is under it, with one copy for all of them. A page of such cards takes two
  passes, or four and a copy under `Overlay`, however many cards it holds
  ([ADR-0429](/docs/adr/ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)).
- **`flui-engine`**: a blurred path under a mode such as `Src`, `DstIn` or `Clear` is a quad of the page's pass, with one
  copy for its neighbours, instead of two passes and a copy of its own.
