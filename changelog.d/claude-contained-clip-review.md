### Changed

- **`flui-engine`**: the `frame submitted` trace event carries `clip_masks`, the passes that
  draw the frame's clip masks, beside the other GPU work it lists; and a later segment under a clip that
  contains its draws reuses that verdict instead of lowering the clip again
  ([ADR-0102](/docs/adr/ADR-0102-immutable-geometric-clip-composition.md)).
