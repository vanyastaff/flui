### Added

- **`flui-layer`**: `SceneVersion::track_damage` answers what a scene's motion tracks change between
  two times, and `MotionTrack::extent` and `TransformTrack::extent` the range a track moves in.

### Changed

- **`flui-engine`**: a tick of a motion track (`AnimatedSlide`, `RenderTransform::set_track`) redraws
  where the moving layer was and where it is, not the whole window
  ([ADR-0530](/docs/adr/ADR-0530-a-tick-redraws-where-its-tracks-stood-and-where-they-stand.md)).
- **`flui-engine`**: `RasterBackend::render` is no longer asked for a full repaint while a track
  moves: a backend that keeps its image between frames adds `SceneVersion::track_damage` itself.
- **`flui-layer`**: `SceneVersion::close_damage` takes the time the tracks are drawn at and a scratch,
  and `TextureDamageScratch` is named `RedrawScratch`.
- **`flui-runtime`**: `TracksDrawn::InFrame` states a `TracksRedraw` in place of `redrawn`: a sink tells
  a draw that changed nothing on the screen from one the window presented.

### Removed

- **`flui-layer`**: `FullReason::TrackSampled`.

### Fixed

- **`flui-layer`**: moving a boundary above a layer with a motion track no longer repaints the whole
  window.
