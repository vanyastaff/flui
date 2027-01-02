### Changed

- **`flui-rendering`**: a row that a clip hides, and that holds no repaint boundary, transform or
  other content the scene reads besides its pixels, is no longer drawn on the first frame of a page
  or after a layout. Its paint runs for the extent of its ink alone: no glyph list is collected and
  no picture is composed, so a window resized over a long page of eager rows pays for the text it
  shows ([ADR-0490](/docs/adr/ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)).
- **`flui-rendering`**: `skip_paint` is asked again when its node or one above it paints. A setter that
  changes the answer marks its node for paint, as `RenderOpacity` and `RenderTransform` do; marking it
  for a composited-layer update alone may keep the subtree as it was.
- **`flui-rendering`**: `PaintContext::canvas` lends a canvas whose command list may lack the texts a
  painter drew, when the render object is out of view. `Canvas::len`, `is_empty` and `bounds` count
  them. A painter that reads the list, or asks for the count or the bounds after a text's shadow, is
  painted wherever it is.

### Added

- **`flui-rendering`**: `PipelineCounters::nodes_measured` counts the nodes whose paint ran for
  their extent alone, and is a counter of a perf baseline.
- **`flui-painting`**: `RecordingCanvas` lends a painter a `Canvas` to record on and answers what it
  drew and whether the drawing moves with the place it was started at (`CanvasRecording`);
  `MeasuringCanvas` lends one that answers how far what is drawn reaches (`RecordingMeasure`), without
  keeping the drawing. `DisplayList::holds_callers_value` answers whether dropping a list can run a
  caller's code, and `DisplayList::shares_callers_values` whether another list keeps those values.
- **`flui-layer`**: `ContentBuilder::entries_since` reads what a content took since a mark.

### Removed

- **`flui-painting`**: `Canvas` is no longer `Clone`. Record once and share the `DisplayList`.

### Fixed

- **`flui-rendering`**: a render object that draws before and after a repaint boundary child keeps
  what it draws after the child when a change of the boundary alone takes it out of the clips.
- **`flui-layer`**: a content or a run a painter gives up drops once the frame is applied and the
  pipeline is free, not when the next frame opens, and a run whose paragraph holds a caller's font
  bytes no longer drops while the pipeline is painting.
- **`flui-painting`**: `DisplayList::clear` leaves an empty list when a recorded 3D scene's
  destructor panics.
