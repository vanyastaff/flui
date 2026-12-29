### Added

- **`flui-rendering`**: `CustomPaintContext::draw_in_moving_color` draws a part of a painter's picture in a colour that follows a
  `ColorTrack`, with no call of the painter on the way, `CustomPainter::motion_settled` tells it that the track rests, and
  `CustomPaintContext::draw_apart` draws from the origin of the box whatever the painter left on the canvas.
- **`flui-widgets`**: `ColorMotion`, a colour for a painter that goes to each target by a track where the raster side can draw it,
  and `MotionScope`, the clocks it runs on.
- **`flui-testing`**: `Frame::tints`, the moving colours of the presented scene as they are drawn.

### Changed

- **`flui-rendering`**: `CustomPaintContext::paint_with` takes the time by which the painter's tracks have rested.
- **`flui-material`**: the state layer of an `InkWell`, the highlight under hover, focus and press, fades with no frame of the tree
  between its start and its end, and goes from one colour to another where only its alpha moved. It is one draw of the well's shape,
  with no clip.
