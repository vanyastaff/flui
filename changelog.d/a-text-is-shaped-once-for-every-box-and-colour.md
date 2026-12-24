### Changed

- **`flui-painting`**: a text context keeps a shaping by what shapes it, so from the third time a text
  is shown it is not shaped again, whatever its width, colour, alignment or line limit, and a label that
  fits its box shares one shaping and one painting in every box it fits. A text whose layout takes more
  than 36 KiB (about 400 characters) is not kept
  ([ADR-0416](/docs/adr/ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)).
  Every recolour of a span tree is `Invalidation::Paint` in `TextPainter::set_text`; one that gave two
  adjacent spans of one colour different ones laid the text out again.
- **`flui-painting`**: a `ParagraphLayout` holds no colour, so `ParagraphLayout::to_shaped` takes no
  arguments and its paragraph is drawn whole in the colour `draw_paragraph` is given. Spans of several
  colours are painted by a `TextPainter`.
