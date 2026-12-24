### Added

- **`flui-engine`**: text on an opaque place takes the red, green and blue stripes of its display, at three
  times the horizontal resolution, in a window whose slot is told their order
  (`SlotChange::Subpixels`), as `flui-app` tells it. Text in a transparent place, in a filtered or
  translucent group and off the device grid stays grayscale, each glyph by itself, so a card in a window on
  Mica has sharp text too (ADR-0528).
- **`flui-platform`**: `SubpixelOrder`, how the stripes of a display's pixel stand;
  `DisplayDescription::subpixels`, read on Windows, X11 and Wayland;
  `SystemPreferences::text_smoothing`, the user's wish, read on Windows and from GNOME's settings; and
  `WindowDisplay::text_stripes`, which puts them together.
- **`flui-protocol`** 0.79: a recording holds the stripes of a display (`Display::stripes`) and the wish
  for them (`Preferences::text_smoothing`).
- **`flui-painting`**: `GlyphKey::with_subpixels` asks for a mask with the coverage of each stripe,
  `GlyphContent::Subpixel`, whose middle channel is the grayscale mask.
