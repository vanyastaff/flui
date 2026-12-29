### Added

- `DecoratedBox::fill_and_border` takes a fill and a border (`FillAndBorder`) that a box reads from
  a `PaintSource` at paint, so an owner that commits others repaints the box and builds nothing.

### Changed

- `TextField` and `InputDecorator` read their fill and underline at paint: a pointer that enters or
  leaves repaints them, and builds the field only where it gives the label, the hint or the
  supporting line another style, as the M3 defaults do for the label of an unfocused field in error.
- `RenderDecoratedBox::decoration` returns a `Cow`, since the fill and the border it paints may
  come from a source.
