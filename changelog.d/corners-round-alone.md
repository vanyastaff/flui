### Added

- **`flui-widgets`**: `AnimatedClipRRect` and `AnimatedClipRSuperellipse` round the corners of their child and move to a new radius
  through a transition, as a motion track where the motion has a closed form: a refresh damages the four corners, not what the clip holds.
- **`flui-objects`**: `RenderAnimatedClip`, a rounded clip whose radius follows an animation or a motion track.
- **`flui-layer`**: `CornerTrack`, a box whose corners move, and `LayerClip`, the still or moving shape of a rounded clip layer.
- **`flui-testing`**: `Frame::clip_rrects`, the shape of each rounded clip layer as the window shows it.

### Changed

- **`flui-layer`**: `ClipRRectLayer::new` and `ClipSuperellipseLayer::new` take a shape or a `CornerTrack`; `clip_rrect()` and
  `clip_superellipse()` answer by value.
- **`flui-rendering`**: `PaintClip::RRect` and `PaintClip::RSuperellipse` hold a `LayerClip`, made of a shape by `into()`.
