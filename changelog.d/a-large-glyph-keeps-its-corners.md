### Fixed

- **`flui-painting`**: text drawn larger than 64 pixels, turned, or in the middle of a zoom keeps the
  corners of its glyphs sharp and their curves smooth at any size. Corners were rounded and curves had
  a wave that showed from about 120 pixels on.
- **`flui-painting`**: a glyph whose contours lie over one another, as those of variable fonts do, shows
  no seam inside it when it is drawn that way.
