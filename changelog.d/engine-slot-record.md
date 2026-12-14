### Fixed

- **`flui-engine`**: a slot's detach takes the slot's record out first and runs every step of
  the release even when an earlier one panics (dropping the surface, the slot's kept textures or
  its chunk recordings), then resumes the first panic. A panic there no longer leaves the surface
  alive, or the slot's recordings kept, while the raster executor reports the slot detached and
  the host destroys its window.
