### Added

- `CubicResampler` (`MITCHELL`, `CATMULL_ROM`, `B_SPLINE`, `try_new`) and `ImageSampling::Cubic` (`MITCHELL`, `CATMULL_ROM`) in `flui-painting`, evaluated in `flui-engine` as a 16-tap Mitchell-Netravali bicubic filter across `ImageFilter::Transform` and `BackdropFilterLayer`.
- `Canvas::draw_inset_shadow` and `DrawOp::InsetShadow` in `flui-painting`, wired into `BoxDecoration::paint` for `BoxShadow { inset: true }` on rectangles, rounded rectangles and circles, and rendered in `flui-engine` as a single-pass analytical inner shadow without offscreen blur passes.
- `Path::from_rsuperellipse`, `Canvas::draw_rsuperellipse` and `DrawOp::RSuperellipse` in `flui-painting`, batched in `flui-engine` through the instanced rounded-superellipse SDF shader for `SrcOver` fills and routed through smooth Hermite cubic contours for strokes, dashes and shader fills.

### Changed

- `Canvas::draw_line` in `flui-engine` renders undashed `SrcOver` solid lines (`Butt`, `Square`, `Round` caps and `0.0` hairlines) through the instanced SDF rectangle pipeline with 1-device-pixel L2-gradient antialiasing instead of aliased triangle tessellation.
- `Canvas::draw_shadow` in `flui-engine` routes unedited `Rect`, circular `Oval` and `RSuperellipse` paths (`Path::analytic_shadow_rrect`) through the single-pass analytical Gaussian shadow batch alongside `RRect`.
- Non-advanced `ImageRepeat` tile draws in `flui-engine` record inline into the active `DrawSegment` instead of splitting into a separate segment, coalescing shared-atlas tiles and icons inside one render pass.

### Fixed

- `tessellate_rrect` and `tessellate_drrect` in `flui-engine` build corner arcs from `lyon::geom::Arc` cubic Beziers instead of single quadratic Beziers, and stroked `Rect`, `RRect`, `Circle`, `Oval` and `Arc` primitives now honor `Paint::dash_pattern`.
- Foreground `ImageFilter::Transform` passes in `flui-engine` keep the full intermediate and output support in `FilterOp` instead of clipping the offscreen framebuffer back to `required_input_bounds`.
