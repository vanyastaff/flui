### Added

- **`flui-painting`**: `scene3d::Model3d` reads a `.glb` with its nodes and animations.
  `Model3d::animation(name)` answers an `Animation3d`, whose `scene_at(time)` is the `Scene3d` of that
  moment: a player, a scrub bar or a scroll offset gives the time. Skins, morph targets and the mix of
  two animations are not read (ADR-0588).
- **`flui-foundation`**: `geometry::UnitQuaternion`, a rotation that mixes with another along the shorter
  arc and turns into a `Matrix4`.

### Fixed

- **`flui-painting`**: a `.glb` whose offset, stride, count, or index of an accessor, a mesh, a material
  or a light is no whole number is refused. It was rounded down, or read as one that is not stated.
- **`flui-painting`**: a `.glb` with a mesh of sparse accessors is refused. It was drawn with the values
  under them.
