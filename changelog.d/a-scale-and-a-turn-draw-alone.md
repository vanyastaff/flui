### Added

- **`flui-layer`**: `TransformTrack::scale` and `TransformTrack::rotation` move a layer about a point,
  and `TransformTrack::matrix_at` answers the matrix of any track at a time.
- **`flui-objects`**: `Movement::Track`, the shape of the motion of a `RenderAnimatedTransform`'s value in its own
  units.
- **`flui-animation`**: `SharedCurve::as_cubic`, `Cubic::control_points`,
  `MotionClock::runs_in_real_time` and `AnimationRegistry::runs_in_real_time`.

### Changed

- **`flui-widgets`**: `AnimatedScale`, `AnimatedRotation` and `AnimatedSlide` state a spring, a cubic
  curve (the default) or a linear one as a motion track: the window redraws what moves at each refresh
  with no frame of the tree, and the motion starts with the build, not with the frame after it.
  A follower, semantics and coordinate queries read such a motion at its end, and one under way
  runs on when its subtree is muted, the motion clock slowed or motion reduced
  ([ADR-0439](/docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)).
- **`flui-layer`**: `CubicBezierTrack::try_continuing_from` arrives with no velocity, as an animation
  of the same curve does.
- **`flui-runtime`**: an application is not settled while a motion track moves: `Tester::settle`,
  `wait.settled` and the driver wait for its rest.

### Fixed

- **`flui-widgets`**: an `AnimatedSlide` under a spring that starts under reduced motion lands at once,
  and one that starts in a muted subtree or on a paused motion clock stands still.
- **`flui-animation`**: a `SharedCurve` handed to a widget again is equal to itself: a widget with a
  curve of the application's own no longer restarts its run at each rebuild.
