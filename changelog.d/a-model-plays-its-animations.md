### Added

- **`flui-painting`**: `scene3d::Model3d` reads a `.glb` with its nodes and animations.
  `Model3d::animation(name)` answers an `Animation3d`, whose `scene_at(time)` is the `Scene3d` of that
  moment: a player, a scrub bar or a scroll offset gives the time. Skins, morph targets and the mix of
  two animations are not read (ADR-0588).
- **`flui-foundation`**: `geometry::UnitQuaternion`, a rotation that mixes with another along the shorter
  arc and turns into a `Matrix4`.

### Fixed

- **`flui-painting`**: a `.glb` that states an offset, a stride or an index that is no whole number is
  refused. It was read as one that states none.
