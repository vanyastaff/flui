### Added

- `RefusedOps::dropped_mask_filters` in `flui-painting` counts the draws a list records whole whose `MaskFilter` no engine route draws (an image, an atlas, a vertex mesh, an arc, a double rounded rectangle), and `Canvas::finish` warns with it beside the refusal counts (ADR-0455 §2, ADR-0306 §4).

### Fixed

- A path, a line, a rectangle, a rounded rectangle, a rounded superellipse, a circle or an oval drawn with both a shader and a `MaskFilter` in `flui-engine` draws the shader through its blurred coverage, instead of blurring the paint's solid colour (a path or a line) or drawing the shader with a hard edge (a shape) (ADR-0455 §2).
- A path's or a line's mask blur in `flui-engine` takes its sigma per device axis, the logical sigma times that axis's scale, so a scale of 2 by 0.5 blurs four times wider across than down instead of blurring both axes by the larger scale.
- The damage extent of a rectangle, an oval, a rounded rectangle or superellipse, a circle, a line or a path drawn with a `MaskFilter` in `flui-painting` covers the blur, three sigma and a pixel past the ink, so a partial repaint no longer leaves the blur's fringe stale.
