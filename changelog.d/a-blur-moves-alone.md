### Added

- **`flui-widgets`**: `AnimatedBlur` blurs its child and moves to a new blur through a transition. A spring,
  a cubic curve (the default) or a linear one is stated as a motion track, so the window redraws the blur
  at each refresh with no frame of the tree.
- **`flui-objects`**: `RenderAnimatedBlur`, a blur that follows an animation or a motion track.
- **`flui-rendering`**: `PaintFilter::tracked_blur`, the filter effect of a blur that moves.
- **`flui-layer`**: `BlurTrack`, and `ImageFilterLayer::tracked` and `filter_at`, the filter drawn at a time.
- **`flui-testing`**: `Frame::image_filters`, the filter of each image filter layer as the window shows it.
