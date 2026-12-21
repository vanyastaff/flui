### Changed

- **`flui-engine`**: whether a partial frame redraws its damage rect by rect or under the bounding
  box is priced per chunk as well as per command, pixel and pass, with weights fitted on a discrete
  and an integrated desktop GPU instead of lavapipe. Several small changes over one large drawing
  take one pass where they took up to eight, about five times less frame time in the `region_cost`
  bench on an RTX 3070 Ti; planning stops reading the scene once the box costs more than the rects
  ([ADR-0304](/docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)).

### Removed

- **`flui-layer`**: `BoundaryContent::commands` and `SubtreeCull::rects_met_by_chunk`, which only
  the engine's region planner read.
