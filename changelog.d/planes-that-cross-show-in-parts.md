### Added

- **`flui-layer`**: `CrossingLayer` and `PlanePart`: planes that go through each other, each in the scene
  once and drawn in parts. `Layer` has the variant `Crossing`.
- **`flui-rendering`**: `PaintContext::with_crossing` records them.

### Changed

- **`flui-widgets`**, **`flui-objects`**: planes of a `Space3d` that cross, or cover each other round in a
  circle, each show, and are hit, where they are the nearest. They were drawn whole, one over the other.

### Fixed

- **`flui-rendering`**: the rect a screen reader gets for a box that goes on past the camera is that of
  what is in front of it.
- **`flui-foundation`**: `Matrix4::camera_at` returns the identity for a distance that is not a finite
  number above nothing, or is too small to divide by.
