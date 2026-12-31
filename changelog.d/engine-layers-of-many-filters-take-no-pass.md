### Changed

- **`flui-engine`**: a layer of several colour filters, or of several `ColorFiltered` in one another, takes no render pass
  and no texture for them: the quad that shows the layer applies up to 16. A page of 24 cards, each through two colour
  matrices, takes 2 passes in place of 49.

### Fixed

- **`flui-engine`**: on Metal a box more than eight million pixels from the origin keeps its sides on the pixel they lie
  on.
