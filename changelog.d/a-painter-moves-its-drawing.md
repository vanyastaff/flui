### Added

- **`flui-rendering`**: `CustomPaintContext::draw_in_motion` draws a part of a painter's picture that grows, moves or fades by the
  tracks of an `InkMotion`, inside a clip that stands, with no call of the painter on the way.
- **`flui-widgets`**: `MotionScope::track_start` answers when a motion a painter states now begins, or that an animation must run
  it, and `MotionScope::now` the time to read one at.
- **`flui`**, **`flui-sdk`**: `painting` names `InkMotion`, `CubicBezier`, `CubicBezierTrack`, `MotionTrack`, `TransformTrack` and
  `TrackError`.
- **`flui-testing`**: `Frame::shown_commands`, the draw commands of the presented scene with the place, opacity, tint and clip their
  layers give them at the time shown.

### Changed

- **`flui-material`**: the waves of an `InkWell` grow and fade with no frame of the tree on the way: one at the press, at the release and
  at the end, and one as a held wave comes to rest.
- **`flui-engine`**: an opacity group whose only content is another one that needs no target needs none either.
