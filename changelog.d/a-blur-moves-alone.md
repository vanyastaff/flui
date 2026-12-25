### Added

- **`flui-widgets`**: `AnimatedBlur` blurs its child and moves to a new blur through a transition. A spring,
  a cubic curve (the default) or a linear one is stated as a motion track, so the window redraws the blur
  at each refresh with no frame of the tree.
- **`flui-objects`**: `RenderAnimatedBlur`, a blur that follows an animation or a motion track.
- **`flui-layer`**: `BlurTrack`, and `LayerFilter`, which an `ImageFilterLayer` and a `BackdropFilterLayer` are made of: a filter
  that stands still or a blur that moves. `filter_at` answers the one drawn at a time.
- **`flui-testing`**: `Frame::image_filters`, the filter of each image filter layer as the window shows it.
