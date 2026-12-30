### Added

- **`flui-rendering`**: `CustomPainter::writes_text`. A painter that answers `false` leaves its
  `CustomPaint` without a dependency on the locale, and is refused `CustomPaintContext::text`.
