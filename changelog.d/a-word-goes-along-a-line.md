### Added

- **`flui-painting`**: `ShapedParagraph::along` sets a shaped paragraph along a line, each letter turned as the
  line goes under it, and `ShapedParagraph::halo` is the shape that reaches past its letters by a width, for a
  word that is legible over anything. `TextPainter::shaped` gives the paragraph a painter draws
  ([ADR-0625](/docs/adr/ADR-0625-a-word-goes-along-a-line-and-under-a-halo-as-the-paragraph-it-is.md)).
