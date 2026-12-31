# ADR-0455: Paint carries mask blur, miter limit, and point cap shape, and a polygon of points is one stroked path

- **Status:** Implemented (2026-12-20)
- **Date:** 2026-12-15
- **Revised:** 2026-12-16 (§3: the limit keeps SVG's ratio, which Lyon halves; a limit below 1,
  negative included, bevels every join instead of failing the stroke; the damage of a mitred
  stroke reaches its miter. §4: a point of width 0 is a hairline point; `Polygon` is one open
  polyline stroked as one path)
- **Superseded-by:** [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
  for §4's `PointMode::Lines` segment-by-segment dispatch when `points.len() >= 4` and the paint
  classifies as `SingleCoverage::Required` only: those pairs fold into one multi-subpath stroked
  `Path` so crossing segments share one depth step and blend once.
- **Superseded-by:** [ADR-0545](ADR-0545-a-draws-blur-is-measured-in-its-own-space-and-the-map-carries-it-whole.md)
  for §2's condition of a conformal transform and its deviation of each device axis
- **Revised:** 2026-12-24: no first set is named in the consequences, since there is none (ADR-0513).
- **Revised:** 2026-12-28 (§2: an arc and a double rounded rectangle blur, as their paths; the
  stroke of a double rounded rectangle follows both contours)
- **Revised:** 2026-12-30 (§3: the corners of a stroke widened to a pixel are cut to one pixel past its
  extent; a longer one stayed in a partial frame once the stroke was gone)
- **Related:** [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  (analytic SDF instances),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (aliased render graph for offscreen passes),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)
  (finite filter parameter validation)
- **Sources:** `flutter/flutter@3.50.3 engine/src/flutter/lib/ui/painting.dart` (`BlurStyle`,
  `MaskFilter.blur`, `Paint.strokeMiterLimit`, `Canvas.drawPoints`);
  `flutter/flutter@3.50.3 engine/src/flutter/impeller/entity/contents/filters/gaussian_blur_filter_contents.cc`;
  `google/skia@main include/core/SkMaskFilter.h`;
  `flutter/flutter@3.50.3 engine/src/flutter/impeller/display_list/dl_dispatcher.cc` (`drawPoints`),
  `impeller/entity/geometry/point_field_geometry.cc` (the hairline point),
  `impeller/entity/geometry/stroke_path_geometry.cc` (`GetStrokeCoverage`);
  `google/skia@e474c1b5 src/core/SkDraw.cpp` (`drawDevicePoints`, `PtProcRec::init`);
  flutter/flutter#97300, flutter/flutter#132436

## Context and problem statement

`flui_painting::paint::Paint` (`crates/flui-painting/src/paint/style.rs`) lacks three fields
that `dart:ui` applications use on ordinary draws:

1. **Mask blur (`MaskFilter`)**: soft edges, outer glows, and inner shadows on a single shape
   or path currently require an explicit `ImageFilterLayer` around the draw, costing an
   offscreen layer allocation even for a simple rounded rectangle.
2. **Stroke miter limit**: `crates/flui-engine/src/record/tessellator.rs` hardcodes `4.0` in
   both stroke tessellation call sites, so an application cannot tune when acute miter joins
   fall back to bevels.
3. **Point cap shape**: `layers/dispatcher/commands.rs::render_points` draws `PointMode::Points`
   as circles regardless of `paint.stroke_cap`, whereas `dart:ui` draws circles for
   `StrokeCap::Round` and squares of side `stroke_width` for `StrokeCap::Butt` and
   `StrokeCap::Square`.

Beside the three fields, `PointMode::Polygon` draws each segment apart through `draw_line` and
adds one from the last point back to the first, where `dart:ui` draws an open polyline. A
polyline drawn segment by segment, as here and in Skia and Impeller, has no join at a corner,
and here and in Skia a translucent corner blends twice.

Which types in `flui-painting` and which execution routes in `flui-engine` give the three fields
without adding offscreen passes to SDF shapes or weakening display-list fingerprinting, and how
does `render_points` stroke a polygon of points?

## Decision drivers

- An SDF shape with a mask blur draws in zero extra render passes, matching Impeller's analytic
  blur path for simple shapes.
- An arbitrary path with a mask blur takes at most two offscreen passes through the ADR-0429
  render graph (rasterize mask, separable blur and composite).
- Non-finite or negative parameters cannot construct a `MaskFilter` or corrupt tessellation
  (ADR-0447).
- `Paint` stays cheap to copy/compare and deterministic in `display_list/fingerprint.rs`.

## Considered options

For `MaskFilter`:

1. **Layer-only blur** (no `Paint` field; callers wrap draws in `ImageFilterLayer`).
   Fails EC4: `BlurStyle::{Solid, Outer, Inner}` cannot be expressed by a plain layer blur, and
   every blurred SDF shape pays an offscreen texture and two passes.
2. **Two-tier execution: analytic SDF blur for boxes/circles, render-graph coverage mask blur
   for paths.**
   Matches Impeller (`FastBlur` / analytic rrect blur for rounded boxes, separable Gaussian
   over a coverage mask for paths) and Skia (`SkBlurMaskFilter`). Zero extra passes for SDF
   shapes; at most two passes for paths.
3. **Always rasterize to an offscreen mask and blur.**
   Uniform code path, but fails the zero-extra-pass bar for SDF shapes (EC4).

For `stroke_miter_limit`:

1. **Keep `4.0` hardcoded.** Fails EC14.
2. **Typed `stroke_miter_limit: f64` on `Paint` (default `4.0`) with finiteness check at the
   tessellator seam.** The limit keeps SVG's and Skia's meaning, so one below 1 bevels every
   join; a non-finite one fails the stroke.

For `PointMode::Points`:

1. **Always draw circles (current).** Fails EC14.
2. **Dispatch on `paint.stroke_cap`:** `StrokeCap::Round` draws filled circles of radius
   `stroke_width / 2`; `StrokeCap::Butt` and `StrokeCap::Square` draw filled squares of side
   `stroke_width` centered at each point through `draw_rect`, so they batch into `RectInstance`
   under any affine transform (including rotation).

For `PointMode::Polygon`:

1. **A closed polygon of separate lines.** Each segment and a closing one from the last point to
   the first through `draw_line`. Draws a segment `dart:ui` does not, leaves a notch at each
   corner and blends a translucent corner twice.
2. **Open, segment by segment** (Skia's `SkDraw::drawDevicePoints`, Impeller's
   `DlDispatcherBase::drawPoints` with a reused depth). No join at a corner (flutter#97300); FLUI
   has no per-draw depth to keep a translucent corner covered once.
3. **One open path through the points, stroked.** The paint's join at each corner, one
   coverage, one tessellation and one dash pattern along the whole polyline.

## Decision

Chosen: option 2 for `MaskFilter`, the miter limit and `PointMode::Points`; option 3 for
`PointMode::Polygon`.

### §1 `BlurStyle` and `MaskFilter` in `flui-painting`

`flui_painting::paint` defines:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlurStyle {
    /// Fuzzy inside and outside.
    Normal,
    /// Solid inside, fuzzy outside.
    Solid,
    /// Nothing inside, fuzzy outside.
    Outer,
    /// Fuzzy inside, nothing outside.
    Inner,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaskFilter {
    style: BlurStyle,
    sigma: f64,
}
```

`MaskFilter::blur(style: BlurStyle, sigma: f64) -> Option<Self>` returns `None` when
`!sigma.is_finite() || sigma <= 0.0` (ADR-0447). `sigma` is in logical pixels, matching
`dart:ui` `MaskFilter.blur`; the map of the draw carries the blur with the shape (ADR-0545).

`Paint` gains `pub mask_filter: Option<MaskFilter>` (default `None`) and builder
`Paint::with_mask_filter(mut self, filter: MaskFilter) -> Self`. `display_list/fingerprint.rs`
hashes `mask_filter` by `(style as u8, sigma.to_bits())`.

### §2 Analytic SDF blur and path mask blur in `flui-engine`

- **SDF shapes (`draw_rect`, `draw_rrect`, `draw_circle`, `draw_oval`, `draw_rsuperellipse`)**:
  when `paint.mask_filter` is `Some(filter)` with a solid `SrcOver` fill (no shader) under an
  affine transform of full rank, the engine
  encodes `BlurStyle` in two unused bits of `ShadowInstance::flags`
  (`shaders/effects/shadow.wgsl`, bits 2 and 3; bits 0 and 1 hold `SHADOW_FLAG_INSET` and
  `SHADOW_FLAG_SUPERELLIPSE`). Because `ShadowInstance` already carries four independent
  elliptical radii (`outer_radii_x`, `outer_radii_y`), an inverse 2x2 affine (`inv_linear`) and
  the sigma, from which its shader blurs the shape by its convolution
  ([ADR-0479](ADR-0479-a-shapes-blur-is-its-convolution-with-the-gaussian-integrated-row-by-row.md)),
  analytic `MaskFilter` adds zero new pipelines and
  zero extra render passes:
  - `Normal`: `blur_alpha`
  - `Solid`: `shape_alpha + blur_alpha * (1.0 - shape_alpha)` (exact `SrcOver` of the crisp
    shape over the blurred mask, avoiding the 1-px AA-edge dip of `max`)
  - `Outer`: `blur_alpha * (1.0 - shape_alpha)`
  - `Inner`: `blur_alpha * shape_alpha`
- **Arbitrary paths, lines, strokes, non-`SrcOver` blends, and shader
  fills**: any shape draw with `paint.mask_filter` past the solid `SrcOver` fill route
  converts its outline to `Path` and shares the path coverage-blur route. The engine rasterizes
  the draw's coverage into an aliased render-graph transient (ADR-0429), blurs it with the
  existing separable Gaussian pass (at most 2 passes), and composites with the `BlurStyle` mask
  formula above. The passes hold the covariance the map makes of `sigma` (ADR-0545 §2).
  Destination-replacing and
  saturating Porter-Duff modes (`Clear`, `Src`, `SrcIn`, `SrcOut`, `DstIn`, `DstAtop`,
  `Modulate`, `Plus`) composite through `blend_porter_duff_covered` so partial blur coverage
  feathers the blend and zero coverage outside the halo leaves the destination untouched. A
  shader fill's coverage is blurred in opaque white into an isolated layer, which adds an
  offscreen pass, the shader is drawn `SrcIn` over the layer's extent, and the layer composites
  with the paint's blend mode and alpha. A fragment program's `uv` spans the geometry's own box
  over that extent, clamped to the box's edge past it, as it does without the blur. The layer's
  bounds size its offscreen and join no clip, and the extent is cut to the clip's preimage, so a
  nearly singular transform cannot refuse the draw. At the layer nesting limit the draw takes its
  route without the layer, and the recording fails on that limit as any layer past it does.
- **Arcs and double rounded rectangles** have no instance that blurs, so the painter draws the
  outline as a path whenever the paint holds a mask filter, a shader through it included
  (`FramePainter::draw_arc`, `draw_drrect`). A stroke of a double rounded rectangle, blurred or
  not, follows both contours as one path, as Flutter 3.50.3 strokes one
  (`impeller/display_list/canvas.cc:1294-1308`); both draw the shapes where they were recorded.
- **Images, atlases and vertex meshes**: no route blurs them.
  The op is recorded whole, draws sharp, and the list counts it in
  `RefusedOps::dropped_mask_filters` (ADR-0306 §4), which is no refusal. A paragraph holds no
  paint, so no mask filter reaches text.
- **Damage**: a rectangle, an oval, a rounded rectangle or superellipse, a double rounded
  rectangle, a circle, an arc, a line, a set
  of points or a path whose paint holds a mask filter spreads its damage extent by three sigma
  and a pixel on both axes of the target (`DrawOp::damage_bounds`).

### §3 `stroke_miter_limit` on `Paint`

`Paint` gains `pub stroke_miter_limit: f64` (default `4.0`) and builder
`Paint::with_stroke_miter_limit(mut self, limit: f64) -> Self`. `display_list/fingerprint.rs`
hashes `stroke_miter_limit.to_bits()`.

Both stroke tessellation sites in `crates/flui-engine/src/record/tessellator.rs` read
`paint.stroke_miter_limit` instead of `4.0`, through one `stroke_options`. The limit is SVG's
and Skia's: a join keeps its miter while the miter's length, inner corner to outer tip, is at most
`limit` stroke widths, `1 / sin(θ / 2)` for the angle `θ` between the segments, so a right
angle keeps its miter from a limit of √2 and a limit of 1 or less, negative included, bevels every
join. Lyon measures the miter from the stroke's centre, half that length, so it is handed half the
limit, set on `StrokeOptions::miter_limit` because `with_miter_limit` panics below 1. A
non-finite limit fails the stroke (`a_miter_limit_is_the_svg_ratio_and_below_one_bevels_every_join`).
A stroke widened to a pixel (ADR-0454 §5) is cut to a smaller limit, `2 + limit * w` for its own width `w` in pixels:
its corners then reach no more than one pixel past what the extent below tells of it, the one damage adds around it.

A mitred join reaches `limit / 2` stroke widths past its corner, so the damage of a stroke that
turns corners (a path, an arc, a double rounded rectangle, a polygon of points) reaches the larger
of two widths and
`limit / 2` widths (`DrawOp::damage_bounds`, `a_mitred_join_extent_reaches_its_miter_limit`), as
Impeller's stroke coverage reaches `miter_limit * 0.5` widths.

### §4 Points, lines and polylines in `PointMode`

`layers/dispatcher/commands.rs::render_points` reads the paint whatever its style.

`PointMode::Points` converts the paint to `PaintStyle::Fill` for every cap (a stroke paint drew
hollow rings for `StrokeCap::Round` before) and dispatches on `paint.stroke_cap`:

- `StrokeCap::Round`: filled circles of radius `paint.stroke_width * 0.5` through
  `painter.draw_circle`.
- `StrokeCap::Butt | StrokeCap::Square`: filled squares of side `paint.stroke_width` centered
  at each point, drawn through `painter.draw_rect` with the fill paint (preserving color,
  blend mode, shader, mask filter, and `anti_alias`), so squares rotate cleanly under any
  affine transform and batch into `RectInstance`.
- A width of 0 or less is a hairline point one device pixel across, as a stroke of width 0 is a
  hairline (ADR-0098 §6): a hairline line of no length through `painter.draw_line`, whose caps
  alone draw, with a butt cap squared and no dash pattern, which a segment of no length has
  nothing to cut. Skia (radius 0.5 for width 0) and Impeller (a radius of at least half a device
  pixel) draw the same pixel.

`PointMode::Lines` strokes each pair of points as its own segment; an odd last point is left out.

`PointMode::Polygon` is one open polyline through the points, stroked as one path through
`painter.draw_path`: each corner takes the paint's join, and a translucent corner is covered
once. Skia (`SkDraw::drawDevicePoints`) and Impeller (`DlDispatcherBase::drawPoints`) stroke the
polyline segment by segment, so a corner has no join, and Skia blends a translucent corner twice
(flutter#97300, flutter#132436); one path costs one tessellation and keeps the dash pattern
continuous through the corners.

## Targets

| Target | Bar | Held by |
|---|---|---|
| Pipelines built on a frame | 0 new pipelines (`ShadowInstance` flags reuse) | ADR-0456 warm-up tests |
| Extra render passes for SDF shape with `MaskFilter` | 0 | `mask_filter_readback_analytic_sdf` (pass counter) |
| Extra render passes for path with `MaskFilter` | at most 2 | `mask_filter_readback_arbitrary_path` (pass counter) |
| All four `BlurStyle` variants on SDF shape and path | exact coverage inside, outside, and on fringe | `mask_filter_readback_analytic_sdf`, `mask_filter_readback_arbitrary_path` |
| Stroked shapes and all 29 blend modes with `MaskFilter` | every shape stroked across all four `BlurStyle`s and filled across all 29 `BlendMode`s feathers on its fringe and leaves pixels outside the halo untouched | `mask_filter_shapes_blur_strokes_and_every_blend_mode` |
| Every route carries the blur by the map | shapes, hinted paths, unhinted paths, and lines blur by `sigma` local units within 6 levels under `scale(2, 0.5)`, `scale(4, 0.5)`, a 30-degree turn, and shear | `a_shapes_blur_is_carried_by_its_map`, `shapes_and_paths_blur_alike_under_any_map`, `a_shaded_path_is_its_gradient_times_its_blurred_coverage`, `a_blurred_line_takes_its_sigma_per_axis`, `a_wide_path_blur_samples_each_axis_at_its_own_texel`, `each_axis_takes_its_own_sigma` |
| A shader through a mask blur | the shader times the blurred coverage within 6 levels for a rectangle (also at 2 by 0.5), a rounded rectangle, a circle and a path; a stroked rectangle and an acute mitred path, an oval, a stroked oval, a rounded superellipse and a line as their plain blurred draw | `a_shaded_shape_keeps_its_mask_blur`, `a_shaded_path_is_its_gradient_times_its_blurred_coverage`, `a_shaded_stroke_keeps_its_blur_past_its_miters`, `a_shaded_oval_superellipse_and_line_keep_their_blur` |
| A shaded mask blur's paint | half alpha, `Multiply` and both within 6 levels of the expected composite; a fragment program's `uv` on its own box within 6 levels; a circle of radius 0 or less as without the blur; a negative stroke as a hairline; a frame under a scale of 1 by 1e-5 renders | `a_shaded_blur_keeps_its_paint_alpha_and_blend`, `a_blurred_fragment_program_keeps_its_uv_on_its_box`, `a_shaded_circle_of_no_radius_draws_as_without_its_blur`, `a_shaded_blur_of_a_negative_stroke_is_a_hairline`, `a_shaded_blur_under_a_nearly_singular_transform_renders` |
| Arcs and double rounded rectangles read their paint | under a stroke, all four `BlurStyle`s and a gradient, within 2 levels of the path of their outline | `an_arc_and_a_ring_draw_by_their_paint_as_their_paths_do` |
| A mask filter no route draws | each image op, an atlas and a vertex mesh kept whole, counted once, drawn sharp | `a_mask_filter_no_route_blurs_is_counted_once_and_its_draw_kept`, `an_image_and_a_mesh_with_a_mask_filter_draw_sharp_and_count_once` |
| Damage of a mask blur | three sigma and a pixel past the ink on shapes, lines, points (including width 0), and paths; partial repaint clears and draws the full halo | `a_mask_filters_extent_holds_its_blur`, `a_blurred_point_repaints_its_full_halo_on_partial_damage` |
| Miter limit at and past threshold | sharp miter below limit, bevel past limit, a right angle mitred at exactly √2 | `miter_limit_readback`, `a_miter_limit_is_the_svg_ratio_and_below_one_bevels_every_join` |
| Damage of a mitred stroke | covers the miter tip at limits 8 and 16, two widths under a limit of 4; an extent past the `f64` range is unbounded | `a_mitred_join_extent_reaches_its_miter_limit`, `an_extent_past_the_f64_range_is_unbounded` |
| Square points under rotation | rotated square corners covered and outer corners empty | `square_points_readback` |
| Hairline points | one device pixel for every cap, style and dash pattern, at scale 1 and 2, the pixels beside it at most 16 | `a_hairline_point_draws_one_device_pixel` |
| Polyline | open, stroked under a fill paint, the paint's join at the corner (miter, round, bevel), a translucent corner within 8 of 255 of the body | `a_polygon_is_one_open_polyline_stroked_with_its_join` |
