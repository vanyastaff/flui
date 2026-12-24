### Added

- **`flui-engine`**: text on an opaque place takes the red, green and blue stripes of its display, at three
  times the horizontal resolution, in a window whose slot is told their order
  (`SlotChange::Subpixels`). Text in a transparent place, in a filtered or translucent group and off the
  device grid stays grayscale, each glyph by itself, so a card in a window on Mica has sharp text too
  (ADR-0526). No host tells the order yet.
- **`flui-platform`**: `SubpixelOrder`, how the stripes of a display's pixel stand.
- **`flui-painting`**: `GlyphKey::with_subpixels` asks for a mask with the coverage of each stripe,
  `GlyphContent::Subpixel`, whose middle channel is the grayscale mask.
