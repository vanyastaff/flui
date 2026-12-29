### Added

- `DecoratedBox::fill_and_border` takes a fill and a border (`FillAndBorder`) that a box reads from
  a `PaintSource` at paint, so an owner that commits others repaints the box and builds nothing.

### Changed

- `TextField` and `InputDecorator` read their fill and underline at paint: a pointer that enters or
  leaves repaints them, and builds the field only where a theme gives the hint, the supporting line or
  the label another style.
- `RenderDecoratedBox::decoration` returns a `Cow`, since the fill and the border it paints may
  come from a source.
