### Added

- **`flui-painting`**: a box among the words of a text. A `PlaceholderSpan` stands inside any span and is
  a box of its line: it takes one position of the text, a U+FFFC, is aligned against the font of the span
  that holds it and makes its line as tall as itself. `PlaceholderSpan::fixed` states the size;
  `PlaceholderSpan::measured` leaves it to the measurement, which is given one `PlaceholderDimensions` for
  each with `TextMeasurement::placeholders`. `TextPainter::placeholder_rects` and `placeholder_rect` answer
  where the layout has each, `None` for one a line limit cuts or an ellipsis hides, by the
  `PlaceholderOrdinal` that `InlineSpan::placeholder_offsets` names. A box of another size breaks the lines again
  without a shaping ([ADR-0452](/docs/adr/ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)).
- **`flui-painting`**: `LongTextPainter::placeholder_rect`, and `ParagraphSpec::inline_boxes` with its
  `InlineBoxSpec` for a caller that shapes a paragraph itself. `TextLayoutError` gains `PlaceholderCount`,
  `InvalidPlaceholderSize`, `InvalidPlaceholderBaseline` and `InvalidPlaceholderOffset`. `PlaceholderSpan::TEXT` is
  the character a placeholder is in a text.
- **`flui-painting`**: no widget measures a child for a placeholder yet. A `RichText` or a `RenderParagraph` whose text
  holds a `PlaceholderSpan::measured` fails its layout with `PlaceholderCount`; `PlaceholderSpan::fixed` works there.
- **`flui-painting`**: `text_boundaries::line_break_between`, whether a line may end between two characters by
  UAX #14.

### Changed

- **`flui-painting`**: breaking: `TextSpan::children` is a `Vec<InlineSpan>`, so a placeholder can be a child of a
  span. `with_child` and `with_children` take text spans as before. `TextSpan::visit` visits text spans alone.
- **`flui-painting`**: breaking: `PlaceholderSpan` states who sizes its box (`size`, a `PlaceholderSize`) beside
  its `alignment` and `baseline`, and `PlaceholderDimensions` is what was measured for one, `width`, `height` and
  `baseline_offset`, each a public field: `PlaceholderDimensions::new` is gone, and so are the methods `width`, `height`,
  `alignment`, `area` and `aspect_ratio` of both types. `PlaceholderSpan::fixed` and `measured` replace `new` and
  `with_baseline`. `InlineSpan::Placeholder` holds an `Arc<PlaceholderSpan>`; `InlineSpan::from` makes one. The serialized
  form of a placeholder, and of a span with children, changes with them.
- **`flui-painting`**: breaking: `TextSpan::link_covers_text` is `link_covers_content`: a link that holds only a
  placeholder is a link.
- **`flui-painting`**: breaking: `LongTextPainter::set_text` takes the byte offsets of the text's measured
  placeholders beside the text, and `ParagraphSpec` has a field more, `inline_boxes`.
- **`flui-painting`**: a placeholder reserves the box it states. It was drawn as the glyph of a U+FFFC.
- **`flui-painting`**: a U+FFFC is a grapheme and a word of its own, whatever mark or joiner stands beside it, in
  `text_boundaries`, in hit testing and in the editor.
