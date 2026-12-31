### Changed

- **`flui-engine`**: the coverage masks that the draws of one pass read are drawn in one pass into one texture;
  each took its own ([ADR-0499](/docs/adr/ADR-0499-a-clip-mask-is-tiles-cut-on-the-cpu-along-its-contours.md)).
- **`flui-foundation`**: `RasterWork::clip_masks` counts the passes that draw clip masks, not the masks.
