### Added

- **`flui-widgets`**: `MeshGradientBox` fills its box with a gradient over a grid of coloured points, behind
  its child. `AnimatedLerp` moves from one such gradient to another point by point.
- **`flui-painting`**: `MeshGradient`, whose points may stand anywhere and carry Bézier handles
  (`MeshPoint`, `MeshHandles`), its colours mixed in Oklab without overshoot, and
  `Canvas::draw_mesh_gradient`. Only the points go to the GPU.
- **`flui-objects`**: `RenderMeshGradient`.
