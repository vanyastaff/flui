### Changed

- **`flui-engine`**: an image or glyph the memory budget evicts no longer drops every kept
  recording. A kept recording holds the generation of each image and glyph it draws and is
  recorded again only when one of them was evicted or placed again since, so an animated image
  over the budget evicts its own earlier frames while the rest of the scene still replays its
  recordings. An image's bind group is keyed by the image and its generation, and goes in the
  pass that evicts its texture.
