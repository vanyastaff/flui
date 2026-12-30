### Fixed

- **`flui-engine`**: what lies beneath a box no longer shows faintly through a side that stands on the pixel grid, and a
  part of a window drawn anew looks as the whole does, on a card that interpolates coarsely (Direct3D's WARP, Adreno).
  Boxes, gradients, arcs and fills by an image or a program measure their edge from the centre of the pixel.
