### Added

- **`flui-layer`**: `RepeatTrack` (`MotionTrack::Repeat`), a motion that repeats without end, evenly or in
  steps, and `SceneVersion::track_rests`
  ([ADR-0439](/docs/adr/ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)).
- **`flui-widgets`**: `RepeatingMotion`, for a widget whose motion repeats while it is shown: the raster side
  moves it with no frame of the tree, and an `AnimationController` does while the motion clock is slowed or
  paused.
- **`flui-rendering`**: `PaintContext::draw_in_motion`, by which a render object states the motion of a part of
  its picture.
- **`flui-objects`**: `RenderSkeleton::set_sweep` and `ShimmerBand::travel`.
- **`flui-animation`**: `Vsync::listen_pace` tells when `Vsync::runs_in_real_time` may answer otherwise.

### Changed

- **`flui-widgets`**, **`flui-cupertino`**: `Shimmer` with its `Skeleton`s and `CupertinoActivityIndicator` are
  painted once and moved by the raster side, so a loading screen builds and paints nothing while it waits,
  and goes on moving while the UI thread is busy. `CupertinoActivityIndicator` moved to another frame
  registry goes on with its cycle, where it stood for the time of the move.

### Fixed

- **`flui-engine`**: `RasterSender::take_track_settled` tells of each track that comes to rest, not only of the
  last one of the scene, so what was moved by a track that rests beside one that moves on is painted at
  rest at once.
