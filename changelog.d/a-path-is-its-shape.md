### Changed

- **`flui-engine`**: a path made as a rectangle, an oval, a rounded rectangle or a rounded superellipse is
  drawn as that shape under every paint, and not by a plain fill alone. A stroke of it, or a fill that is
  aliased, blended or shaded, can move by up to half a pixel to the device grid, where the plain fill and the
  clip of the same path end.
