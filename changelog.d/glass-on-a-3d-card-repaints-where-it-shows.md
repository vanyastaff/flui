### Fixed

- **`flui-layer`**: a `BackdropFilter`, a blur or another image filter inside a `Transform3d` with a
  camera repaints where the camera shows it. With frosted glass on such a card, any change in the window
  repainted all of it. A filter that reaches past the window, or past a clip around the card, repaints all
  that shows inside that edge.
- **`flui-engine`**: a backdrop filter inside a layer that an image filter or a camera draws reads the same
  pixels in a partial frame as in a full one. A full frame read up to a pixel or two past them, and on planes
  of a 3D space that go through each other also ink that shows nowhere.
