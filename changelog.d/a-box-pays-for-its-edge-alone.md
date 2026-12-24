### Changed

- **`flui-engine`**: a rounded box, a border and a box that a gradient fills ask only the pixels along their edge for their
  distance to it. The middle of a filled box takes its colour with no more work, and the middle of a border is not drawn.

### Fixed

- **`flui-engine`**: an opaque stroke that crosses itself keeps its colour on the edge of a rounded clip when its content
  was first drawn without the clip. Before, the pixels where its parts cross on that edge were too dark.
