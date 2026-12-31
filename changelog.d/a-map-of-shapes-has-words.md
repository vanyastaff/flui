### Added

- **`flui-map`**: the names of places, streets and waters on a map of shapes (ADR-0628). `MapStyle::streets` writes them, and
  `MapLayer::words` writes those of any other style: along a street or over a place, upright however the map is turned,
  with a halo, never one over another. `MapStyle::language` asks for them in a language, `greatest_first` and `as_large_as` say
  which go first and which are too small, and `MapPalette` has their colours.
- **`flui-sdk`**: `painting` names `TextPainter`, `TextConstraints` and `ShapedParagraph`.

### Changed

- **Breaking:** **`flui-map`**: `MapWidth` is `ByZoom`, since it says the size of words too, and `MapWidth::by_zoom` is
  `ByZoom::new`.
