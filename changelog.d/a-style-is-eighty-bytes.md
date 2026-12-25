### Changed

- **`flui-painting`**: a `TextStyle` is 80 bytes, where it was 224, and its fields are private. It is
  written with its `with_*` methods, most of which also take an `Option` whose `None` inherits, and read
  with a method of each property's name (`style.font_size()`, `style.fill()`). The properties few styles set
  (background, word spacing, fallback fonts, font features and variations, shadows, decoration) are
  behind one shared pointer, so a style without them holds no block for them. Its serialized form is the same.
- **`flui-objects`**: a `RenderParagraph` keeps what answers its links and shows its selection behind a
  pointer, and makes it when the text first has either.

### Added

- **`flui-painting`**: `TextStyle::with_fill`, `with_background_color`, `with_font_family_or_inherit`,
  `with_font_family_fallback`, `with_font_features`, `with_font_variations` and `with_shadows`.
