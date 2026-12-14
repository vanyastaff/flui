### Changed

- **`flui-engine`, `flui-app`**: a window that stays shown but draws nothing gives its GPU
  context's transient pools (spare layer targets, pooled buffers, scratch) back once no slot has
  drawn for 10 seconds, on the raster thread and on an inline executor alike, and keeps the
  recordings, glyphs, pipelines and image textures, so the next frame re-records nothing. An
  application's loop gives the owner one turn at that time and asks no window for a frame.
  `RasterBackend` gains `reclaim_transient`; `RasterExecutor::idle_release_at` and
  `StepOutcome::idle_release_at` answer the time an owner that turns its executor itself owes
  that turn at.
