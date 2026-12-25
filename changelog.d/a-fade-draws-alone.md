### Changed

- **`flui-widgets`**: `AnimatedOpacity` states a spring, a cubic curve (the default) or a linear one as
  a motion track: the window redraws the fade at each refresh with no frame of the tree. The fade
  starts with the build, not with the frame after it. A child that fades out leaves semantics as the
  fade begins, and one that fades in enters them then.

### Added

- **`flui-objects`**: `RenderAnimatedOpacity::set_track` states the whole motion of the alpha.
- **`flui-rendering`**: `PaintEffects::fade`, an alpha that follows a motion track.
- **`flui-testing`**: `Frame::opacities`, the alpha of each opacity layer as the window shows it.
