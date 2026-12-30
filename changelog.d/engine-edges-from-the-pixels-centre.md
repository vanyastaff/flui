### Fixed

- **`flui-engine`**: what lies beneath a box no longer shows faintly through a side that stands on the pixel grid on a
  card that interpolates coarsely (Direct3D's WARP, Adreno), and such a side is the same in a part of a window drawn
  anew as in the whole. It holds for boxes, gradients, arcs, and boxes filled by an image or a program, which measure
  their edge from the centre of the pixel.
