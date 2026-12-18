### Added

- **`flui-painting`**: a font's `SVG ` glyphs draw in colour, through a bounded subset interpreter
  into the colour-glyph canvas, in the order `COLR`, `SVG `, bitmap strike, outline. Paths, basic
  shapes, `use`, linear and radial gradients, clip paths, group opacity, `currentColor` (the
  run's colour) and `var(--colorN, fallback)` (the face's `CPAL` palette) are read; a glyph that
  uses more, or passes a bound on its document's stored or inflated bytes, nodes, operations,
  references or nesting, draws its outline, and its neighbours in the same document still draw
  ([ADR-0476](/docs/adr/ADR-0476-an-svg-glyph-is-read-by-a-bounded-subset-interpreter-into-the-colour-glyph-canvas-and-draws-its-outline-where-it-uses-more.md)).
- **`flui-painting`**: `FontRasterizer::take_svg_glyphs_drawn_as_fallback`, and the `testing`
  fonts `svg_glyph_font` and `svg_glyph_font_over_strike` with `SvgDocument`.
- **`flui-foundation`**: `RasterCounters::svg_glyphs_drawn_as_fallback`, the `SVG ` glyphs a
  frame drew as their outline, each counted once while its refusal is cached; the frame trace
  and the devtools timeline carry it.

### Changed

- **`flui-painting`**: a face with an `SVG ` table counts as a colour face in the fallback-face
  lookup, so it joins the emoji generic and stays out of the text lists, as a `COLR` face does.
