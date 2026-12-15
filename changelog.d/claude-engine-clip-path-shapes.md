### Fixed

- **`flui-engine`**: a clip to a path made as one rectangle, oval, rounded rectangle or rounded
  superellipse is the clip of that shape. A `Material` clips its child to the path of its shape,
  and that clip walked every edge of the contour for every sample of every pixel: a phone screen
  with three clipped cards asked for more clip membership work than a frame admits and its frame
  failed with `PreparedResourceLimit`. Such a screen now resolves no clip mask where the corners
  are circular, the clip of a rectangle or rounded rectangle given as a path ends where its fill
  does when it stands off the device grid, and a circle or an oval given as a path costs a
  sixtieth or less of the clip work its contour took.
