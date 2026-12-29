### Added

- **`flui-painting`**: `typography::SharedText`, a string its copies share. `&str`, `String`, `Box<str>`, `Cow<str>`, `char` and `Arc<str>` convert into it, and an `Arc<str>` is taken without a copy. It is a `ViewValue`, so a derived view may hold one.

### Changed

- **`flui-painting`, `flui-widgets`, `flui-objects`**: the string given to a `Text` is the one its paragraph, its layout and its selection read, with no copy on the way; laying out, sizing or measuring a paragraph again copies no text either. `Text::new`, `TextSpan::new`, `TextSpan::styled` and `InlineContentBuilder::text` take `impl Into<SharedText>` where they took `impl Into<String>`, and a function that hands its own `impl Into<String>` on to them takes `impl Into<SharedText>`. `TextSpan::text` is an `Option<SharedText>`; `to_plain_text` of a span and `RenderParagraph::plain_text` answer a `SharedText`. A type of your own that converts into a `String` or a `&str` is converted first: `Text::new(String::from(value))`.
- **`flui-painting`**: the spans of a `ParagraphSpec` are `(SharedText, Option<TextStyle>)`.
- **`flui-rendering`**: `UnfitText::text` is a `SharedText`.
