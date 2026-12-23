### Fixed

- **`flui-native`**: a page shows an image cursor (`Cursor::Image`) in Safari, and shows its own
  pixels in a browser that guards canvas readback against fingerprinting. The image is written as a
  PNG directly; it went through a canvas, whose `toDataURL` such a browser answers with changed
  pixels or with none.
