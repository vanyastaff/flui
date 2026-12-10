### Added

- **Motion tracks**: `flui_layer` gains `MotionTrack` (`SpringTrack`, `CubicBezierTrack`),
  `TransformTrack`, `TrackTime`, `TrackSample`, `TrackCadence`, `TrackSettled` and `TrackError`: an
  animation stated as a pure function of time, evaluated in closed form with no allocation, whose
  settle time is part of the value and whose `try_retarget` keeps value and velocity (ADR-0439).
  `TransformLayer::tracked` and `OpacityLayer::tracked` carry one, `TransformLayer::sample` and
  `OpacityLayer::alpha_at` read it at a time, and `SceneVersion::tracks_settle_at` says when a
  scene's last track rests.
- **Raster executor**: a `SceneSnapshot` that states a `cadence` is drawn at the newest tick of
  it, and while one of its tracks moves the executor draws it again at each later tick with no
  frame from the owner, on a raster thread too. `StepOutcome` reports `ticks` and `next_tick`,
  and `RasterSender::take_track_settled` the frame and the tick the scene came to rest at.
- **Hit testing**: `flui_rendering::pipeline::HitQuery` names the time a hit test reads tracks
  at; `RenderTransform::set_track` states a translation track, and the node is hit where the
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
- **A tracked layer in an application** is drawn at rest: no host states a cadence yet
  ([gaps](/docs/gaps.md#accepted-adr-sections-not-built-yet)).
