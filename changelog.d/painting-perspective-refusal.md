### Added

- **`flui-foundation`**: `Matrix4::has_perspective_row` answers whether a finite matrix maps the
  `z = 0` plane projectively
  ([ADR-0465](/docs/adr/ADR-0465-a-canvas-op-recorded-under-a-perspective-row-is-refused-at-recording-and-perspective-is-drawn-by-a-transform-layer.md)).
- **`flui-painting`**: `RefusedOps::perspective` counts the ops a canvas refused under a
  perspective row, and `RefusedOps::non_finite()` sums the two non-finite reasons.

### Changed

- **`flui-painting`**: a `Canvas` refuses an op recorded under a transform with a perspective row
  by its kind and counts it: a draw and a colour fill are left out, a clip hides what follows
  until its scope's restore, and a save layer composites nothing whatever its blend mode. A
  `Transform3d` layer draws a subtree under a camera
  ([ADR-0465](/docs/adr/ADR-0465-a-canvas-op-recorded-under-a-perspective-row-is-refused-at-recording-and-perspective-is-drawn-by-a-transform-layer.md)).
