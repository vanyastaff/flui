# ADR-0455: Paint carries mask blur, miter limit, and point cap shape

- **Status:** Accepted (2026-12-16)
- **Date:** 2026-12-15
- **Revised:** 2026-12-16 (§3: the limit keeps SVG's ratio, which Lyon halves; a limit below 1,
  negative included, bevels every join instead of failing the stroke)
- **Related:** [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  (analytic SDF instances),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (aliased render graph for offscreen passes),
  [ADR-0447](ADR-0447-a-subtrees-filter-and-its-group-blend-are-paint-effects.md)
  (finite filter parameter validation)
- **Sources:** `flutter/flutter@3.50.3 engine/src/flutter/lib/ui/painting.dart` (`BlurStyle`,
  `MaskFilter.blur`, `Paint.strokeMiterLimit`, `Canvas.drawPoints`);
  `flutter/flutter@3.50.3 engine/src/flutter/impeller/entity/contents/filters/gaussian_blur_filter_contents.cc`;
  `google/skia@main include/core/SkMaskFilter.h`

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

Which types in `flui-painting` and which execution routes in `flui-engine` give all three
without adding offscreen passes to SDF shapes or weakening display-list fingerprinting?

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

## Decision

Chosen: option 2 for each of the three items.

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
`!sigma.is_finite() || sigma <= 0.0` (ADR-0447). `sigma` is in logical pixels (scaled by the
active transform's device scale at record time, matching `dart:ui` `MaskFilter.blur`).

`Paint` gains `pub mask_filter: Option<MaskFilter>` (default `None`) and builder
`Paint::with_mask_filter(mut self, filter: MaskFilter) -> Self`. `display_list/fingerprint.rs`
hashes `mask_filter` by `(style as u8, sigma.to_bits())`.

### §2 Analytic SDF blur and path mask blur in `flui-engine`

- **SDF shapes (`draw_rect`, `draw_rrect`, `draw_circle`, `draw_oval`, `draw_rsuperellipse`)**:
  when `paint.mask_filter` is `Some(filter)` with a solid `SrcOver` fill, the engine encodes
  `BlurStyle` in two unused bits of `ShadowInstance::flags` (`shaders/effects/shadow.wgsl`,
  bits 2 and 3; bits 0 and 1 hold `SHADOW_FLAG_INSET` and `SHADOW_FLAG_SUPERELLIPSE`). Because
  `ShadowInstance` already carries four independent elliptical radii (`outer_radii_x`,
  `outer_radii_y`), an inverse 2x2 affine (`inv_linear`), `device_blur_sigma`, and `erf_approx`,
  analytic `MaskFilter` adds zero new pipelines (keeping ADR-0420's first set unchanged) and
  zero extra render passes:
  - `Normal`: `blur_alpha`
  - `Solid`: `shape_alpha + blur_alpha * (1.0 - shape_alpha)` (exact `SrcOver` of the crisp
    shape over the blurred mask, avoiding the 1-px AA-edge dip of `max`)
  - `Outer`: `blur_alpha * (1.0 - shape_alpha)`
  - `Inner`: `blur_alpha * shape_alpha`
- **Arbitrary paths, strokes, and shader fills**: the engine rasterizes the draw's coverage
  into an aliased render-graph transient (ADR-0429), blurs it with the existing separable
  Gaussian pass (at most 2 passes), and composites with the `BlurStyle` mask formula above.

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

### §4 Square points in `PointMode::Points`

`layers/dispatcher/commands.rs::render_points` converts the paint to `PaintStyle::Fill` for
every `PointMode::Points` cap (fixing the existing bug where a stroke paint drew hollow
rings for `StrokeCap::Round`) and dispatches on `paint.stroke_cap`:

- `StrokeCap::Round`: filled circles of radius `paint.stroke_width * 0.5` through
  `painter.draw_circle`.
- `StrokeCap::Butt | StrokeCap::Square`: filled squares of side `paint.stroke_width` centered
  at each point, drawn through `painter.draw_rect` with the fill paint (preserving color,
  blend mode, shader, mask filter, and `anti_alias`), so squares rotate cleanly under any
  affine transform and batch into `RectInstance`.

## Targets

| Target | Bar | Held by |
|---|---|---|
| Pipelines built on a frame | 0 new pipelines (`ShadowInstance` flags reuse) | ADR-0420 warm-up tests |
| Extra render passes for SDF shape with `MaskFilter` | 0 | `mask_filter_readback` (pass counter) |
| Extra render passes for path with `MaskFilter` | at most 2 | `mask_filter_readback` (pass counter) |
| All four `BlurStyle` variants on SDF shape and path | exact coverage inside, outside, and on fringe | `mask_filter_readback` |
| Miter limit at and past threshold | sharp miter below limit, bevel past limit | `miter_limit_readback` |
| Square points under rotation | rotated square corners covered and outer corners empty | `square_points_readback` |
