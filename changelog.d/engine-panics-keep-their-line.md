### Changed

- `flui-engine`: `ExecutorFailure::TurnPanicked` has the field `location`, and `RasterBackend::take_left_out_panic` and `RasterSender::take_left_out_panic` answer a `CaughtPanic`.

### Fixed

- `flui-engine`: in a debug build whose process records where panics are raised, as one with the development agent does, the report of a panic the raster executor contained and the log line of a panicking wake, pipeline warm-up or cache save name the place.
