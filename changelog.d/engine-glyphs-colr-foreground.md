### Added

- **`flui-painting`**: `RunKey::colr_foreground` keys a glyph with the colour a `COLR` glyph's
  foreground (`CPAL` index `0xFFFF`) paints in; `GlyphKey::SIZE_STEP` is the quarter pixel a key's
  size is rounded to. The `testing` kit adds `colrv1_foreground_font` and `sbix_strike_font`.

### Fixed

- **`flui-engine`**: a `COLR` glyph whose layers paint the foreground colour draws in its run's
  colour (the span's, or the paragraph's where the span has none) on the device grid and under a
  rotation or zoom, where it drew grey; a translucent colour weighs it once, as it weighs a
  rectangle
  ([ADR-0471](/docs/adr/ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)).
- **`flui-painting`**: a colour bitmap strike drawn smaller than its size (a 136 ppem emoji at
  16 px) averages every texel each pixel covers, where four bilinear taps aliased.
- **`flui-engine`**: a glyph atlas page that grows copies the texels it holds instead of
  rasterizing every live glyph again, and drops none.
- **`flui-painting`**: a glyph key rounds its size to a quarter pixel, so text whose font size
  animates rasterizes once per step instead of once per frame.
