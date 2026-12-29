### Added

- **`flui-layer`**: `ColorTrack`, the motion of a colour, and `ColorFilterLayer::tint`, a layer that draws its content in the colour
  the track has at each time.
- **`flui-rendering`**: `PaintContext::with_tint`, the same for a part of what a render object paints.
- **`flui-objects`**: `RenderContainer::with_color_track` states the whole motion of the background.

### Changed

- **`flui-widgets`**: `AnimatedContainer` states a spring, a cubic curve (the default) or a linear one of its `color` as a motion
  track: a refresh redraws the background with no frame of the tree and no paint. The colour starts with the build, not with the
  frame after it.
- **`flui-engine`**: a colour filter that gives its content one colour, and an opacity group whose content a clip on whole pixels,
  the repainted part of a partial frame or the edge of the window cuts, draw boxes and letters with no offscreen target.
- **`flui-animation`**: `MotionUpdate::snap_to` stages an exact value beside the runs of other values.

### Fixed

- **`flui-engine`**: an opacity group whose content crosses the edge of the repainted part, of its scissor or of the window is drawn
  as a full frame draws it, where a target of its own could round a colour one level apart.
- **`flui-layer`**: a scene whose only moving track is a clip that cuts nothing (`Clip::None`) is at rest.
- **`flui-objects`**: a change of the shape of `AnimatedClipRRect` or `AnimatedClipRSuperellipse` updates semantics when the shape at
  rest changes, not only the one shown.
