### Added

- **`flui-layer`**: `TransformTrack::scale` and `TransformTrack::rotation` move a layer about a point,
  and `TransformTrack::matrix_at` answers the matrix of any track at a time.
- **`flui-objects`**: `ValueTrack`, the motion of a `RenderAnimatedTransform`'s value in its own units.
- **`flui-animation`**: `SharedCurve::as_cubic`, `Cubic::control_points`,
  `MotionClock::runs_in_real_time` and `Vsync::runs_in_real_time`.

### Changed

- **`flui-widgets`**: `AnimatedScale`, `AnimatedRotation` and `AnimatedSlide` state a spring, a cubic
  curve (the default) or a linear one as a motion track: the window redraws what moves at each refresh
  with no frame of the tree, and the motion starts with the build, not with the frame after it
  ([ADR-0439](/docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)).
- **`flui-objects`**: `RenderAnimatedTransform::set_track` takes a `ValueTrack` that stands in for the
  animation's value, not an offset over it.
- **`flui-layer`**: `CubicBezierTrack::try_continuing_from` arrives with no velocity, as an animation
  of the same curve does.
- **`flui-runtime`**: an application is not settled while a motion track moves: `Tester::settle`,
  `wait.settled` and the driver wait for its rest.

### Removed

- **`flui-layer`**: `TransformTrack::offset_at`, `velocity_at`, `rest`, `extent`, `try_scaled` and
  `try_retarget`: ask `matrix_at`, or the `MotionTrack`s it is made of.

### Fixed

- **`flui-widgets`**: `AnimatedSlide` under a spring lands at once under reduced motion, and stands still
  in a muted subtree and on a paused motion clock.
- **`flui-animation`**: a `SharedCurve` handed to a widget again is equal to itself: a widget with a
  curve of the application's own no longer restarts its run at each rebuild.
