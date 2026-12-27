### Fixed

- **`flui-engine`**: a raster executor whose owner gave it up while a render, a resize or an upload
  did not return now only lets go of its surfaces once that call returns.
