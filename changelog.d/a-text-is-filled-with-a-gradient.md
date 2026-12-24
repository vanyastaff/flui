### Added

- **`flui-painting`**: `TextStyle::with_gradient` fills a text with a linear, radial or sweep gradient, laid over the
  box of the text the style is set for: a heading, one word of a line, or a text that wraps, centred or not. A
  decoration without a colour of its own takes the gradient, a colour glyph keeps its colours, and a new gradient
  is a repaint that shapes and lays out nothing
  ([ADR-0509](/docs/adr/ADR-0509-a-text-is-filled-with-a-colour-or-a-gradient-and-the-glyph-pipeline-draws-both.md)).
- **`flui-engine`**: a text in a gradient is drawn by its glyphs, at rest from the hinted mask and in motion from the
  distance field, with no layer, no pass and no draw more than a text in a colour, in a list among other labels too.
- **`flui-painting`**: `Gradient` is made from a `LinearGradient`, a `RadialGradient` and a `SweepGradient` by `From`.

### Changed

- **`flui-painting`**: `TextStyle::fill`, a `TextFill`, takes the place of `TextStyle::color`. A literal writes
  `fill: Some(TextFill::Color(color))`, `with_color` is as it was, and a reader of one colour asks `TextFill::flat`.
  With the `serde` feature a style is written with `fill` too, and a `color` written before is not read.
- **`flui-painting`**: `DrawOp::Paragraph` carries a `GlyphFill` where it carried a colour, `ShapedRun::fill` takes the
  place of `ShapedRun::color`, and `glyphs::PlacedGlyph` has no `color`: a glyph has the fill of its run.
  `Canvas::draw_paragraph` takes an `impl Into<GlyphFill>`, so a colour is given as it was.
