### Changed

- **`flui-engine`**: a clip that needs a mask (nested rounded clips, a free-form path, a turned
  rectangle, a cut-out) is worked out on the CPU along its contours, in tiles of 4 by 4 pixels, and
  drawn as quads that carry their coverage. The work follows the length of the edges, where a
  shader asked every pixel of the mask about every edge, and the mask pipeline is two short shaders
  in place of three specialised ones that took seconds to build on Direct3D 12 (ADR-0499).
  The mask of a clip that stands still, moves by whole pixels or repeats in the frame is kept and
  read again.

### Fixed

- **`flui-engine`**: a clip to a path of more than 40 edges over a large area or of more than 512
  commands (65 536 now, within the work the masks of a frame may take), to a shape past 2^20 pixels
  in its own space, or on a device of two uniform buffers a stage draws. Each refused its frame.
- **`flui-engine`**: a rectangle that a masked clip holds whole is no longer cut by a rounded clip
  its mapping squeezes, which the slot of the draw holds only nearly.
