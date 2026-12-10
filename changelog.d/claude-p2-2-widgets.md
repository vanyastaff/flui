### Added

- `Transform3d` in `flui::widgets`: turns its live child about X, Y and Z under a perspective camera (`rotation_x`, `rotation_y`, `rotation_z`, `perspective`, `alignment`, `motion`), backed by `RenderTransform`, so a button or a text field on a tilted card is hit where it is drawn; a card turned past 90 degrees shows its back, mirrored (ADR-0436 §1). The GPU engine does not yet draw a projective transform (`docs/gaps.md`).
- `Scene3dView` in `flui::widgets` and `RenderScene3dView` in `flui-objects`: paints a `Scene3d` over its box, is hit only where a mesh is, so a tap on the empty background reaches what lies behind, and reports the mesh a tap lands on to `on_pick` as a `SceneHit` (ADR-0436 §2).
- `flui::painting::scene3d` and `flui_sdk::painting::scene3d`: the 3D scene types (`Scene3d`, `Mesh3d`, `PbrMaterial`, `Camera3d`, the lights, `SceneHit`) at the facade's and the SDK's paths (ADR-0436 §4).
