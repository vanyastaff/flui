### Fixed

- A path, a line, a rectangle, a rounded rectangle, a rounded superellipse, a circle or an oval drawn with both a shader and a `MaskFilter` in `flui-engine` draws the shader through its blurred coverage, instead of blurring the paint's solid colour (a path or a line) or drawing the shader with a hard edge (a shape) (ADR-0455 §2).
- A path's or a line's mask blur in `flui-engine` takes its sigma per device axis, the logical sigma times that axis's scale, so a scale of 2 by 0.5 blurs four times wider across than down instead of blurring both axes by the larger scale.
- An image, an atlas or a vertex mesh drawn with a `MaskFilter`, which no engine route blurs, is kept and drawn sharp and counted in the new `RefusedOps::mask_filter` of `flui-painting`, which `Canvas::finish` reports with the other refusals.
