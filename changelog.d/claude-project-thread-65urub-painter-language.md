### Added

- **`flui-painting`**: `TextMeasurement::default_language` is the language of a text whose painter is set
  none.
- **`flui-rendering`**, **`flui-objects`**: `PainterLanguage`, and `RenderCustomPaint::language`.

### Changed

- **`flui-rendering`**: `CustomPaintContext::paint_with` takes the `PainterLanguage` of the text the
  painter writes.

### Fixed

- **`flui-widgets`**: what a `CustomPainter` writes through `CustomPaintContext::text` has the forms and
  the Han faces of the application's locale, as a `Text` has, and follows a change of it.
