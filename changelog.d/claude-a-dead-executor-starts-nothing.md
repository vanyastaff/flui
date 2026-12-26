### Fixed

- **`flui-engine`**: a raster executor whose owner gave it up while a render, a resize or an upload
  did not return no longer calls into the window's surface once that call returns.
