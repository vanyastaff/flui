### Fixed

- **`flui-engine`**: a path made as one rectangle, oval, rounded rectangle or rounded
  superellipse is drawn and clipped as that shape. A `Material` fills its surface and clips its
  child by the path of its shape. The clip walked every edge of the contour for every sample of
  every pixel, so a phone screen with three clipped cards asked for more clip membership work
  than a frame admits and its frame failed with `PreparedResourceLimit`; and a rectangular
  surface was tessellated into a four-sample pass. A screen of such surfaces is now drawn in one
  single-sample content pass. It resolves no clip mask where the surface's clip is the only one
  on its child (circular or elliptical rounded-rectangle corners, circles and ovals alike take
  the per-draw clip slot), and one mask a surface, twelve of them within a fortieth of the clip
  work a frame admits, where the surface stands between two other clips. A rectangle, a rounded
  rectangle whose radii fit its box (circular or elliptical), and a rounded superellipse with
  circular corners no wider than half its shorter side given as a path now end on the device
  grid as the same shape drawn directly does, so its antialiased fill and its clip end at one
  edge; an oval and a rounded rectangle whose radii exceed its sides stand where they were
  recorded in both.

### Changed

- **`flui-engine`**: an antialiased fill of a path made as a rectangle moves by up to half a
  pixel at an edge that stands between device pixels, to where `Canvas::draw_rect` draws it,
  and a clip to a path made as a rectangle, a rounded rectangle whose radii fit its box, or a
  rounded superellipse with circular corners moves the same way. The antialiased edge of a path
  made as an oval is the one `Canvas::draw_oval` draws. A golden image of such a path at a
  fractional position is recorded again.
