### Added

- `DefaultTextStyle::live_color` and `AnimatedDefaultTextStyle::live_color` give the text below them
  a colour read from a `PaintSource` at paint, so an owner that commits another repaints the text
  that names none and builds nothing.
- `TextPainter::paint_with_root_color` paints a text whose root span names no fill in a colour
  chosen at paint, and `RenderParagraph::set_root_color` reads that colour from a source.

### Changed

- The Material buttons' label reads its foreground at paint: a style whose `foreground_color` varies
  with the state no longer builds the button on a hover or a press. The `DefaultTextStyle` they
  mount names no fill in its `TextStyle` where the button has a foreground.

### Fixed

- A span that names black in a text whose root names no colour keeps it whatever colour that text
  is painted in.
