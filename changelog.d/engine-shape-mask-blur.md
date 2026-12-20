### Fixed

- **`flui-engine`**: `draw_rect`, `draw_rrect`, `draw_rsuperellipse`, `draw_circle`, and `draw_oval` with `Paint::mask_filter` now blur when stroked, in every `BlendMode`, and under non-uniform scale or shear, taking per-axis device sigma through the coverage-blur route where the conformal analytic SDF route does not apply ([ADR-0455](/docs/adr/ADR-0455-paint-carries-mask-blur-miter-limit-and-point-cap-shape.md)).
- **`flui-painting`**: `DrawOp::Points` damage bounds now expand by `3 * sigma + 1` when `Paint::mask_filter` is set, so partial repaints clear and draw the full blur halo across `PointMode::Points`, `PointMode::Lines`, and `PointMode::Polygon` ([ADR-0455](/docs/adr/ADR-0455-paint-carries-mask-blur-miter-limit-and-point-cap-shape.md)).
