### Added

- **`flui-widgets`**: `AnimatedBackdropBlur` blurs what is behind its child and moves to a new blur through a transition, as a motion
  track where the motion has a closed form. At zero no backdrop is read, unless it is grouped.
- **`flui-objects`**: `RenderAnimatedBackdropBlur`, a backdrop blur that follows an animation or a motion track.
- **`flui-testing`**: `Frame::backdrop_filters`, the filter of each backdrop filter layer as the window shows it.

### Changed

- **`flui-rendering`**: `PaintFilter::image` and `PaintContext::with_backdrop_filter` take an `ImageFilter` or a `BlurTrack`.
