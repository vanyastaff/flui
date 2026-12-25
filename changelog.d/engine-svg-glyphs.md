### Added

- **`flui-painting`**: a font's `SVG ` glyphs draw in colour, through a bounded subset interpreter
  into the colour-glyph canvas, in the order `COLR`, `SVG `, bitmap strike, outline; a `COLR`
  paint too large to draw at a size gives way to the glyph's `SVG ` form. Paths, basic shapes,
  `use`, linear and radial gradients, clip paths, group opacity, `currentColor` (the run's colour)
  and `var(--colorN, fallback)` (the face's `CPAL` palette) are read; a glyph that uses more, or
  passes a bound on its document's stored or inflated bytes, the tags and attributes the parser
  reserves for, its nodes, the nodes and depth its walk visits, its operations, segments, clip
  shapes, references or nesting, draws its outline, and its neighbours in the same document still
  draw. A glyph whose raster makes more passes draws a smaller image, magnified. The converted
  glyphs are kept within 512 entries and 8 MiB
  ([ADR-0476](/docs/adr/ADR-0476-an-svg-glyph-is-read-by-a-bounded-subset-interpreter-into-the-colour-glyph-canvas-and-draws-its-outline-where-it-uses-more.md)).
- **`flui-painting`**: `FontRasterizer::take_svg_glyphs_drawn_as_fallback`, and the `testing`
  fonts `svg_glyph_font`, `svg_glyph_font_over_strike`, `svg_glyph_font_over_colr` and
  `svg_paths_font` with `SvgDocument` and `gzip_member`; the `svg_glyph_convert` bench.
- **`flui-foundation`**: `RasterCounters::svg_glyphs_drawn_as_fallback`, the `SVG ` glyphs a
  frame drew as their outline, each counted once while its refusal is cached; the frame trace
  and the devtools timeline carry it.

### Changed

- **`flui-painting`**: a face with an `SVG ` table counts as a colour face in the fallback-face
  lookup, so it joins the emoji generic and stays out of the text lists, as a `COLR` face does.
- **`flui-painting`**: `FontRegistry::color_glyph_foreground` keys the run's colour on a glyph
  whose `COLR` paint or `SVG ` glyph reads it, either being the form drawn at some size.
