### Added

- **`flui-widgets`**: `DefaultTextStyle::live_color` and `AnimatedDefaultTextStyle::live_color`: the
  text below that names no colour takes one read as it is painted, so a change of it repaints the
  text and builds and lays out nothing
  ([ADR-0423](/docs/adr/ADR-0423-a-controls-state-colours-are-read-at-paint.md)).
- **`flui-widgets`**: `IconThemeData::merge`, the fields of one theme over another's.
- **`flui-painting`**: `TextPainter::paint_with_root_color`, which paints the glyphs whose style
  names no fill in a colour given at paint, and equality of `PaintValue`.
- **`flui-objects`**: `RenderParagraph::set_live_color` and `RenderIcon::set_live_color`.
- **`flui-rendering`**: `LocalRenderNode`, the node of a `LocalRenderInvalidationHandle` without its
  attachment, for an object that listens to nothing until a setter asks.

### Changed

- **`flui-painting`**: `PaintValue::paints_alike` is gone: `==` asks the same.
- **`flui-widgets`**: `IconThemeData::color` is an `Option<PaintValue<Color>>` and the method of that
  name takes a colour or a live value. A reader that wants the colour of the moment calls
  `PaintValue::get`.
- **`flui-material`**: a foreground of a button that varies by state repaints the label and its
  icons and no longer rebuilds the button.
- **`flui-material`**: an `Icon` or an `AnimatedIcon` in the label of an elevated, filled, outlined
  or text button takes the button's foreground, as its text does, in place of the colour of the
  `IconTheme` above the button. One that names its colour keeps it.

### Fixed

- **`flui-material`**: the icon of an `IconButton` takes the opacity, the weight and the other fields
  of the `IconTheme` above the button that the button does not set; the button's own theme hid them.
