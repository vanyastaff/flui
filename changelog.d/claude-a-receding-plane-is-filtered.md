### Fixed

- **`flui-engine`**: content on a plane that recedes from the camera (`Transform3d`) fades as it shrinks
  instead of breaking into shimmering bands: a pixel shows the mean of what it covers, read at up to 16
  points each way.
- **`flui-engine`**: a repaint of a part of the window draws a tilted layer as sharp as the rest of it.
