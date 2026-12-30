### Added

- **`flui-painting`**: an animation of a 3D model fades into another. `Animation3d::pose_at(time)` and
  `Model3d::pose()` answer a `ModelPose3d`, `ModelPose3d::lerp(&a, &b, t)` is the pose between two of one
  model, and `pose.scene()` draws it. A view may keep the pose it showed last, so a fade that is cut short
  goes on from there ([ADR-0601](/docs/adr/ADR-0601-a-moment-of-a-model-is-a-pose-and-two-poses-of-it-mix.md)).
- **`flui-painting`**: a part of a 3D model plays another animation than the rest: an arm waves over a walk.
  `Model3d::part("LeftArm")` finds a node with all it holds, and `ModelPose3d::lerp_part(&walk, &wave, part, t)`
  mixes there alone (ADR-0601 §4).
