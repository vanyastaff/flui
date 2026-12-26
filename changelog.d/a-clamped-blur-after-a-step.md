### Fixed

- **`flui-engine`**: a layer filter with a blur of `TileMode::Clamp` after another step, or before one
  that colours transparent pixels, is drawn wherever its content lies. The layer drew nothing once its
  content was a viewport away, and with the colouring step the blur did not carry the edge of its content
  on.
