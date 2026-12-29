### Added

- `TextWrap::Balance`: a heading is broken as in the narrowest box with as many lines, so a last word seldom stands alone (ADR-0581).

### Changed

- `Text::wrap`, `RichText::wrap`, `RenderParagraph::with_wrap`, `TextPainter::with_wrap` and `ParagraphSpec::wrap` take a `TextWrap` and not a `bool`: `wrap(false)` is `wrap(TextWrap::NoWrap)` (ADR-0581).
