### Added

- **`flui-painting`**: `FontRegistry::is_color_glyph` says whether a glyph draws from its `COLR`
  paint or a colour bitmap, `FontRasterizer::color_image` says where a key's colour image lies
  without drawing it (`ColorImage`), and `ShapedRun::grid_placement` returns the `GridPlacement`
  that places a run's glyphs on the device grid one at a time. The `testing` feature adds
  `colrv1_large_font`, `colrv1_variable_font` and `sbix_strikes_font` (`SbixStrike`).
- **`flui-foundation`**: `RasterCounters::color_glyphs_unplaced` counts the resting colour glyphs
  the glyph atlas could not place at their device size, which drew their 48 px field image.

### Changed

- **`flui-engine`**: glyph coverage goes through Skia's correcting table for the blend in sRGB
  encoding, in both glyph pipelines and on both routes, so dark text on a light background no
  longer reads heavier than light text on a dark one; a text shadow's silhouette and a colour
  glyph's texels are not corrected. Text drawn by earlier versions changes weight at its edges
  ([ADR-0471](/docs/adr/ADR-0471-glyph-coverage-follows-skias-correcting-table-and-a-resting-colour-glyph-draws-at-its-device-size.md)).
- **`flui-engine`**: a colour glyph larger than 64 device pixels on the device grid, at rest or
  moving by a translation, draws at its device size, up to 256 px and that image scaled above it,
  instead of its 48 px image magnified; under a moving scale or rotation, and under a rotation,
  skew or non-uniform scale, it keeps the 48 px image.
