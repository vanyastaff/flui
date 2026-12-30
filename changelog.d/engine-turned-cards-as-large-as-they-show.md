### Added

- **`flui-layer`**: `TransformLayer::holding` states the box of what a layer with a camera holds, and `extent` reads it.

### Changed

- **`flui-engine`**: a card turned under a camera (`Transform3d`, `Space3d`) is drawn into a texture as large as it shows,
  where it took one up to twice as large. A page of 24 turned cards in a window of 640 by 480 is 3 render
  passes in place of 13.
