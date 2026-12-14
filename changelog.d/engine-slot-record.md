### Fixed

- **`flui-engine`**: a slot's detach releases the window's surface before any step that can
  unwind (dropping the slot's kept textures or its chunk recordings), so a panic there no longer
  leaves the surface alive while the raster executor reports the slot detached and the host
  destroys its window.
