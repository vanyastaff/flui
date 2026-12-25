### Added

- **`flui-painting`**: `TextPainter::first_glyph_drop`, how far the first glyph stands from where a line
  of the face that draws it has it, when that is not the face the line is of.

### Changed

- **`flui-painting`**: a character is drawn in the first family of `TextStyle::font_family` and
  `font_family_fallback` that has it. A listed family was used only where the ones before it were not
  installed, so a font an application ships for a second script, or for the icons its first icon font
  lacks, drew nothing unless the platform had one too
  ([ADR-0505](/docs/adr/ADR-0505-a-glyph-is-looked-for-in-every-family-its-style-lists.md)).
- **`flui-painting`**: the warning about an icon family with no face in the font collection is also given
  for a family a style lists as a fallback.
- **`flui-objects`**: an `Icon` that only changes its colour is painted again over the glyph it has,
  with no layout and no shaping.
- **`flui-objects`**: an `Icon` whose glyph is of another face than its first family's, one its style lists
  or one of the platform's, stands where an icon of that face does. It stood as far off as the two faces'
  baselines are apart: an eighth of an em for a glyph of Material Icons behind CupertinoIcons.
