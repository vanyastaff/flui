### Added

- **`flui-widgets`**: `AnimatedClipRRect` and `AnimatedClipRSuperellipse` cut their child to a shape in its box, by a radius for each
  corner and an inset for each side, and move to a new shape through a transition, as motion tracks where the motion has a closed
  form: a refresh damages strips along the sides and the corners that moved, not what the clip holds.
- **`flui-objects`**: `RenderAnimatedClip`, a rounded clip whose shape, an `InsetClip`, follows an animation or motion tracks.
- **`flui-layer`**: `ClipTrack`, a box with a `ClipMotion` of its sides and corners, and `LayerClip`, the still or moving shape of a
  rounded clip layer.
- **`flui-testing`**: `Frame::clip_rrects`, the shape of each rounded clip layer as the window shows it.

### Changed

- **`flui-layer`**: `ClipRRectLayer::new` and `ClipSuperellipseLayer::new` take a shape or a `ClipTrack`; `clip_rrect()` and
  `clip_superellipse()` answer by value.
- **`flui-rendering`**: `PaintClip::RRect` and `PaintClip::RSuperellipse` hold a `LayerClip`, made of a shape by `into()`.
