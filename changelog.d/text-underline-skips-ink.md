### Added

- **`flui-painting`**: `TextDecoration::skip_ink` (`TextDecorationSkipInk`: `Auto`, `None`, `All`), CSS's
  `text-decoration-skip-ink`.

### Changed

- **`flui-painting`**: an underline or an overline stops short of a glyph that crosses it, a tail of `g`, `p`
  or `y`, and goes on past it, in every style. `with_skip_ink(TextDecorationSkipInk::None)` draws it whole.
