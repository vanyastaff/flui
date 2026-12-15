### Fixed

- **`flui-engine`**: a path made as one rectangle, oval, rounded rectangle or rounded
  superellipse is drawn and clipped as that shape. A `Material` fills its surface and clips its
  child by the path of its shape. The clip walked every edge of the contour for every sample of
  every pixel, so a phone screen with three clipped cards asked for more clip membership work
  than a frame admits and its frame failed with `PreparedResourceLimit`; and a rectangular
  surface was tessellated and resolved through a supersampled tile of its own, up to three
  render passes a surface. A screen of such surfaces is now drawn in one content pass. It
  resolves no clip mask where the corners are circular and the surface's clip is the only one
  on its child, and one mask a surface, twelve of them within a fortieth of the clip work a
  frame admits, where the surface stands between two other clips. A rectangle, and a rounded
  rectangle or superellipse with circular corners no wider than half its shorter side, given as
  a path now end on the device grid as the same shape drawn directly does, so its antialiased
  fill and its clip end at one edge; an oval and a rounded rectangle with an elliptical corner
  stand where they were recorded in both.

### Changed

- **`flui-engine`**: an antialiased fill of a path made as a rectangle moves by up to half a
  pixel at an edge that stands between device pixels, to where `Canvas::draw_rect` draws it,
  and a clip to a path made as a rectangle or as a rounded shape with circular corners moves the
  same way. The antialiased edge of a path made as an oval is the one `Canvas::draw_oval` draws.
  A golden image of such a path at a fractional position is recorded again.
