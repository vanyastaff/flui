### Added

- **Motion tracks reach the application** (ADR-0439): each frame states the cadence its scene's
  tracks are sampled on, from the frame's time and the window's refresh interval
  (`ScenePublication::cadence`), and the raster host builds its `SceneSnapshot` with it, so the
  raster side draws a tracked layer at each tick with no frame from the tree. An inline executor
  (the Web, macOS, X11, phones) draws it in the window's own frames, which the window asks for while
  a track moves.
- **`AnimatedSlide`** with a `spring` motion, in a tree bound to a UI runtime, states the move as
  one motion track instead of animating frame by frame: the raster side draws it, a pointer event
  hits the child where the track places it at the event's time, and a new offset given mid-flight
  restates the track from the place and velocity shown.
- **`RenderAnimatedTransform::set_track`** and **`drawn_track`**: a translation states its whole
  motion over the animation's value, in the units of that value.
- **`RenderObject::track_settled`** (and its `RenderBox` twin): the raster side's report that a
  scene's tracks came to rest reaches each render object whose layer carries one, through
  `UiRuntime::settle_tracks` and `PipelineOwner::settle_tracks`.
- **`MotionTrack::try_scaled`** and **`TransformTrack::try_scaled`**: a track restated in another
  unit, such as a slide stated in fractions of a box and drawn in its pixels.
- **`SpringDescription::natural_frequency`** and **`damping_ratio`**: the spring's ω and ζ.
- **`TimerHandle::clock`**: the UI runtime's clock, whose epoch a track's times count from.
- **`flui_testing`**: `Frame::shown_at` is the tick the window shows now, `Frame::transforms`
  reads each tracked layer at it, and `HeadlessSink::cadence` is the cadence the last presented
  frame stated.

### Changed

- **Pointer hit tests** read a scene's tracks where they are drawn at the event's time: at the tick of
  the cadence the frame on screen stated, or, where the window's frames draw them, as the last frame
  did. An OS drag event, which carries no time, reads them as they are drawn now.
