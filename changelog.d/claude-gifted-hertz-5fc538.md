### Added

- **`flui-layer`**: `SceneVersion::region_cull`, a `SubtreeCull` of every rect of a region at once.

### Changed

- **`flui-engine`**: whether a partial frame redraws its damage rect by rect or under the bounding
  box is priced per chunk as well as per command, pixel and pass, with weights fitted on a discrete
  and an integrated desktop GPU instead of lavapipe. Eight small changes over one drawing of 20 000
  rects take one pass where they took eight, about a sixth of the frame time in the `region_cost`
  bench on an RTX 3070 Ti
  ([ADR-0304](/docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)).

### Removed

- **`flui-layer`**: `BoundaryContent::commands`, which only the engine's region planner read.
