### Changed

- **`flui-engine`, `flui-app`**: a window that stays shown but draws nothing gives its GPU
  context's transient pools (spare layer targets, pooled buffers, scratch) back once no slot has
  drawn for 10 seconds, on the raster thread and on an inline executor alike, and keeps the
  recordings, glyphs, pipelines and image textures, so the next frame re-records nothing.
  `RasterBackend` gains `reclaim_transient`, and `StepOutcome` reports `idle_release_at`, the
  turn an owner that turns its executor itself owes for it.
