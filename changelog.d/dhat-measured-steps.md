### Added

- `flui_testing::perf::MEASURED_STEPS`, the frame every `perf::measure` window runs its
  steps in: `SiteProfiler::finish(MEASURED_STEPS)` keeps only a window's allocations.

### Fixed

- The facade `perf` target's DHAT sites listed nothing: it summed within
  `perf::window::measure`, which no frame of a profile's stack contained in the workspace's
  line-tables-only dev build, where `measure` is inlined.
