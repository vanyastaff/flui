### Added

- **`flui-painting`**: `FontRegistry::color_glyph_foreground` keys a `COLR` glyph whose paint reads the
  foreground (`CPAL` index `0xFFFF`) with the text's colour, made opaque, and leaves every other
  key as it was; `GlyphKey::rounded_size` and `GlyphKey::SIZE_STEP` give the quarter pixel a key's
  size is rounded to. The `testing` kit adds `colrv1_foreground_font` and `sbix_strike_font`.

### Changed

- **`flui-painting`**: `ShapedRun::placed_glyphs` keys no `COLR` foreground; the renderer keys it
  through `FontRegistry::color_glyph_foreground`. A glyph smaller than an eighth of a device pixel keys
  size zero and draws nothing.

### Fixed

- **`flui-engine`**: a `COLR` glyph whose layers paint the foreground colour draws in its run's
  colour (the span's, or the paragraph's where the span has none) on the device grid and under a
  rotation or zoom, where it drew grey; a translucent colour weighs it once, as it weighs a
  rectangle. A colour animation rasterizes such a glyph once per colour and any other glyph, a
  fade or a text shadow once
  ([ADR-0413](/docs/adr/ADR-0413-glyph-rasterization-over-skrifa-and-zeno.md) §2).
- **`flui-painting`**: a colour bitmap strike drawn smaller than its size (a 136 ppem emoji at
  16 px) averages every texel each pixel covers, where four bilinear taps aliased.
- **`flui-engine`**: a glyph atlas page that grows copies the texels it holds instead of
  rasterizing every live glyph again, and drops none.
- **`flui-painting`**: a glyph key rounds its size to a quarter pixel, so text whose font size
  animates rasterizes once per step instead of once per frame.
