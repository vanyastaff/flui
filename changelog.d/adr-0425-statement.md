### Added

- **`flui-layer`**: `TransformMotion` (`AtRest`, `Moving`, `TransformMotion::when`), and a `TransformLayer`
  states whether its content moves: `TransformLayer::at_rest`, `TransformLayer::moving` and
  `TransformLayer::motion` ([ADR-0425](/docs/adr/ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)). The engine reads the matrix alone, so no
  pixel moves.
- **`flui-rendering`**: `PaintTransform`, a matrix with its `TransformMotion`, exported with `TransformMotion`
  at `flui::rendering` and `flui_sdk::rendering`.
- **`flui-widgets`**: `Transform::motion` and `Container::transform_motion` state a transform
  `Moving`; `AnimatedContainer`, the reorderable list's lift, the interactive viewer's held
  contact and fling, and the slide, scale and rotation transitions state theirs.
- **`flui-material`**: the shared-axis page transition states its transforms `Moving` while
  its route runs.

### Changed

- **`flui-rendering`**: `PaintEffects::with_transform`, `PaintContext::with_transform` and
  `FragmentOp::PushTransform` take a `PaintTransform` in place of a `Matrix4`.
- **`flui-layer`**, **`flui-engine`**: `LayerBuilder::push_transform` takes a
  `TransformLayer`, and the engine's state stack takes `&TransformLayer`.
- **`flui-objects`**: `RenderTransform` and `RenderContainer` paint a translation as a child
  offset only at rest: a moving translation keeps its layer, so a frame of the run patches it in
  place. A changed `RenderTransform::with_motion` or motion of `RenderContainer::with_transform` marks a
  composited-layer update, or a paint where the layer comes or goes.

### Removed

- **`flui-layer`**: `TransformLayer::new`; build a layer with `TransformLayer::at_rest` or
  `TransformLayer::moving`.
