### Fixed

- **`flui-engine`**: content on a plane that recedes from the camera (`Transform3d`) fades evenly as it
  shrinks instead of breaking into shimmering bands: a pixel shows the mean of what it covers.
- **`flui-engine`**: a repaint of a part of the window draws a tilted layer as sharp as the rest of it.
