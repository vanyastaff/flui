### Added

- **`flui-widgets`**, **`flui-objects`**: `Space3d` stands live widgets in one 3D space, each a
  `Plane3d` with a pose of its own, under one camera: a cube, a ring of cards, a card with two sides
  (`Plane3d::hidden_from_behind`). The nearer plane covers the farther and is hit first, asked
  where the two share the screen and not at their middles.
- **`flui-foundation`**: `Matrix4::camera_at`, the camera at a distance from the plane.
