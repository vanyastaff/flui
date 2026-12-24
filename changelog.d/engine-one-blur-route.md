### Added

- **`flui-painting`**: `BlurAxis`, how a blur of one sigma is drawn along an axis: its halvings,
  the sigma and the radius of the Gaussian left after them, and its reach in device pixels, which
  the renderer and the damage closure share.

### Changed

- **`flui-engine`**: every blur is drawn by one route, which halves its input until a sigma of 1.5
  to 3.3 texels is left, blurs that by a kernel of its exact variance and doubles it back. A blur
  of sigma 5 or 10 reads 4 to 8 texels a pixel where it read 34 to 66, the kernel of a sigma of 2 to
  540, the greatest it draws, is within one 8-bit level of the Gaussian where a wide one was up to four
  off, and an animated sigma changes no shape on its way. A blurred panel costs the area it shows, and
  one that slides over still content does not shimmer, nor create a texture while its blur stays inside
  the window
  ([ADR-0506](/docs/adr/ADR-0506-a-blur-halves-its-input-to-a-sigma-of-one-and-a-half-to-three-texels-and-one-route-draws-every-sigma.md)).
- **`flui-layer`**: a blur's damage reaches at most five sigmas and a pixel past what changed, where
  it reached up to ten.

### Fixed

- **`flui-engine`**: a backdrop filter of two transforms that move everything out of view, before a
  colour step that colours transparency, draws that colour, as the same chain does on a layer, and
  a blur after such a step no longer fades at the window's edge. A layer whose blur is too narrow
  to show is drawn as it is and no longer left out of its frame.
- **`flui-layer`**: the damage of a blur under a scale of one axis over a rotation covers all the
  renderer draws of it, where it stopped short.
