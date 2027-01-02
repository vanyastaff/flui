### Added

- `flui-foundation`, `flui-protocol` (0.112), `flui-runtime`: add `RasterPhases::work_micros` (excluding `present` vsync wait) and additive `PerfReport::{raster_time, gpu_time}` distributions populated from `FrameSnapshot::raster` and eager/late GPU timestamp readbacks (ADR-0388).
