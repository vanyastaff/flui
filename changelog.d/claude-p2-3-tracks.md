### Added

- **Motion tracks**: `flui_layer` gains `MotionTrack` (`SpringTrack`, `CubicBezierTrack`),
  `TransformTrack`, `TrackTime`, `TrackSample`, `TrackCadence`, `TrackSettled` and `TrackError`: an
  animation stated as a pure function of time, evaluated in closed form with no allocation, whose
  settle time is part of the value and whose `try_retarget` keeps value and velocity (ADR-0439).
  `TransformLayer::tracked` and `OpacityLayer::tracked` carry one, `TransformLayer::sample` and
  `OpacityLayer::composite_at` read it at a time, and `SceneVersion::tracks_settle_at` says when a
  scene's last track rests.
- **Raster executor**: a `SceneSnapshot` that states a `cadence` is drawn at its frame's time until
  the refresh it is seen at (`TrackCadence::seen_at`), and while one of its tracks moves the executor
  draws it again: a raster thread at each later tick with no frame from the owner, an owner that turns
  the executor itself in its windows' frames (`RasterExecutor::step_with`, `Ticks::InFrame`,
  `FrameSink::draw_tracks`). `StepOutcome` reports `ticks`, `RasterExecutor::next_track_tick` when the
  next is due, `RasterSender::take_track_settled` the frame and the tick the scene came to rest at, and
  `take_tracks_cut` that the ticks ended before that, after which the owner owes a frame.
- **Hit testing**: `flui_rendering::pipeline::HitQuery` names the time a hit test reads tracks
  at; the hook `transform` of a configuration states a track in its `Pose`, and the node is hit where the
  track has it at that time.

### Changed

- **`RasterBackend::render`** takes the time its scene's tracks are sampled at as a fifth
  argument; a backend that draws no track ignores it.
- **`RenderObject::hit_test_transform`**, and the `RenderBox` and `RenderSliver` hooks of that
  name, take the query's time as a second argument.
- **`PipelineOwner::hit_test` and `hit_test_from`** take `impl Into<HitQuery>` where they took a
  `PointerKind`; a `PointerKind` converts, and reads every track at rest.
- **`TransformLayer::is_identity`** is false for a tracked layer whose resting matrix is the
  identity.
