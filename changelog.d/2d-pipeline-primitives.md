### Added

- `CubicResampler` (`MITCHELL`, `CATMULL_ROM`, `B_SPLINE`, `try_new`), `InvalidCubicResampler`, and `ImageSampling::Cubic` (`MITCHELL`, `CATMULL_ROM`, `B_SPLINE`) in `flui-painting`, evaluated in `flui-engine` as a 16-tap Mitchell-Netravali bicubic filter across `ImageFilter::Transform` and `BackdropFilterLayer`.
- `Canvas::draw_box_shadow`, `DrawOp::BoxShadow`, `BoxShadowSide` and `EdgePlacement` in `flui-painting`, exported from `flui::painting` and `flui-sdk` too: the shadow a box casts outside itself or inside its padding box, by its silhouette, offset, `BlurSigma` and colour. `BoxDecoration::paint` records a `BoxShadow` with them, `inset: true` included, for a rectangle, a rounded rectangle and a circle (the outer shadow of a `BoxShape::Circle` without a blur is a `DrawOp::Circle`), and `flui-engine` draws it in one analytic pass with four independent elliptical corner radii under any 2D affine transform.
- `Path::from_rsuperellipse`, `Path::rect_hint`, `Path::oval_hint`, `Path::rsuperellipse_hint`, `Canvas::draw_rsuperellipse` and `DrawOp::RSuperellipse` in `flui-painting`, batched in `flui-engine` through the instanced rounded-superellipse SDF shader for circular-corner `SrcOver` fills and routed through smooth Hermite cubic contours for strokes, dashes, elliptical corners and shader fills.

### Changed

- `Canvas::draw_line` in `flui-engine` renders undashed `SrcOver` solid lines (`Butt`, `Square`, `Round` caps and perpendicular 1-device-pixel `0.0` hairlines) through the instanced SDF rectangle pipeline with L2-gradient antialiasing instead of aliased triangle tessellation.
- `Canvas::draw_shadow` in `flui-engine` routes unedited `Rect`, `Oval` and `RSuperellipse` paths (`Path::rect_hint`, `Path::oval_hint`, `Path::rsuperellipse_hint`) alongside `RRect` through the single-pass analytical Gaussian shadow shader with four independent elliptical corner radii, `n = 4` superellipse evaluation and full 2D affine transforms.
- `ClipRSuperellipse` in `flui-engine` evaluates the analytical `n = 4` superellipse outward normal (`sdRoundedSuperellipseNormal`) instead of `sdRoundedBoxNormal` for 1-device-pixel antialiasing under anisotropic transforms.
- Non-advanced `ImageRepeat` tile draws in `flui-engine` record inline into the active `DrawSegment` behind a `CachedImageCheckpoint` instead of splitting into a separate segment, coalescing shared-atlas tiles and icons inside one render pass.

### Fixed

- Rounded rectangles and rings drawn as paths in `flui-engine` share `flui_painting::paint::Path`'s cubic-Bezier corner arc builder instead of single quadratic Beziers, and stroked `Rect`, `RRect`, `Circle`, `Oval` and `Arc` primitives honor `Paint::dash_pattern`.
- `ImageFilter::Transform` chains in `flui-engine` allocate per-epoch compact stage framebuffers (`FilterOp::pass_frames`) bounded by each stage's backwards demand instead of clipping upscaled or translated outputs to `required_input_bounds` or unioning distant input and output regions into one oversized texture.
