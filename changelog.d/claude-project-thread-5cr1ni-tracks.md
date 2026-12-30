### Added

- **`flui inspect`**: the time line has a row of the inputs, each as long as it waited for the frame that
  answered it, and rows of the Rust heap and of what the engine held on the GPU, where the app counts them.
  "Heaviest" lists the steps of the raster and the passes of the GPU by their names.
- **`flui-driver`**: `TimeLine::tell` takes in the app's events: `TimeLine::inputs` lists the inputs, each with the frame that followed it, on the axis
  of the work, and `Segment::gpu_memory_bytes` says what the GPU held after a frame. `Breakdown::steps` adds up
  the engine's steps by their names.

### Changed

- **`flui inspect`**: the time line is no longer zoomed out or moved past what it recorded.
