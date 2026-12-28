# ADR-0479: A shape's blur is its convolution with the Gaussian, integrated row by row

- **Status:** Accepted (2026-12-17)
- **Date:** 2026-12-17
- **Superseded-by:** [ADR-0545](ADR-0545-a-draws-blur-is-measured-in-its-own-space-and-the-map-carries-it-whole.md)
  for §1 and §3: the shape and its Gaussian are evaluated in the shape's own space under every map
- **Related:**
  [ADR-0427](ADR-0427-a-rounded-box-and-its-concentric-border-are-one-analytic-instance-and-early-z-reorders-runs-that-do-not-overlap.md)
  (the shadow keeps its own instance and pipeline),
  [ADR-0428](ADR-0428-a-paths-drop-shadow-is-its-silhouette-blurred-by-a-render-graph-chain.md)
  (a path's shadow is its silhouette blurred, the same convolution by another route),
  [ADR-0455](ADR-0455-paint-carries-mask-blur-miter-limit-and-point-cap-shape.md) §2 (a
  conformal `MaskFilter` blur of a shape is this instance),
  [ADR-0231](ADR-0231-superellipse-hit-testing.md) (the exponent-4 corner curve a rounded
  superellipse draws)
- **Sources:** Raph Levien, "Blurred rounded rectangles" (2020);
  `linebender/vello@237b71a3e096` `vello_gpu_shaders/shaders/helpers/blurred_rounded_rect.wesl`
  and `vello_common/src/encode.rs`; `flutter/flutter@5605b71427f1`
  `engine/src/flutter/impeller/entity/shaders/rrect_blur.frag`,
  `impeller/entity/contents/solid_rrect_like_blur_contents.cc` and
  `impeller/entity/shaders/rsuperellipse_blur.frag`; flutter#192189; Evan Wallace, "Fast Rounded
  Rectangle Shadows" (madebyevan.com); `google/skia@main`
  `src/gpu/graphite/render/AnalyticBlurRenderStep.cpp`

## Context and problem statement

`ShadowInstance` (`crates/flui-engine/src/shaders/effects/shadow.wgsl`) draws a drop shadow, an
inset shadow's hole and, under a conformal map, a `MaskFilter` blur of a rectangle, rounded
rectangle, oval or rounded superellipse, with four elliptical corners under the full affine map,
in one instanced pass. The
blur it computed was `0.5 - 0.5 erf(d / (σ√2))` of the device distance `d` to the shape's edge:
a straight edge's profile at every point. That gives a sharp corner a half where the convolution
gives a quarter, and lights a box near σ in size as though it were wide: a 10 by 10 chip at σ 8 is
0.73 at its centre where the convolution is 0.22. Over σ 0.5 to 20 its error reaches 143 levels
of 255 on rectangles and 148 on rounded rectangles.

The blur of a shape is its coverage convolved with an isotropic Gaussian of σ device pixels. How
does one fragment compute it, for every corner shape the instance carries, at what accuracy and
what cost?

## Decision drivers

- A shadow is a card's, a FAB's, a dialog's: every shadowed pixel pays the fragment cost, so the
  per-pixel work is bounded by a small count of transcendental functions and has a measured frame
  time.
- The result is the convolution within a stated bound on every shape the instance carries:
  sharp, circular, elliptical and quartic corners, four of them independent, pills and circles.
- One route for a corner shape: two formulas for neighbouring radii show a seam where a radius
  crosses from one to the other.
- A quarter turn of a shape turns its shadow, and a turned, scaled or reflected shape blurs as the
  shape the device sees.
- No texture, binding or pass beside the instance (ADR-0427 §1, ADR-0455 §2).

## Considered options

Measured against the convolution over σ 0.5 to 20, sides 4 to 100, radii from a tenth of the
short half side to all of it, at 289 points a shape out to three σ: the largest error in levels
of 255, then the mean in levels, for each shape family. The cost is what the shader evaluates per
pixel of a rounded corner.

| Shape | 1. Distance | 2. Levien | 3. Levien ratio and rows | 4. Rows, 8 | Rows, 12 |
|-------|-------------|-----------|--------------------------|------------|----------|
| Rectangle | 142.7 | 16.9 | 0.1 | 0.1 | 0.1 |
| Circular corners | 147.5 | 23.3 | 21.5 / 0.39 | 7.3 / 0.06 | 2.7 / 0.04 |
| Superellipse corners | | 19.0 | 12.7 / 0.24 | 11.6 / 0.07 | 6.2 / 0.05 |
| Elliptical corners, sides up to 2.5:1 | | 45.6 | 8.0 / 0.26 | 8.2 / 0.14 | 5.0 / 0.09 |
| Elliptical corners, thinner | | 106.3 | 17.3 / 0.40 | 17.5 / 0.30 | 10.3 / 0.17 |
| Per pixel of a rounded corner | 1 `erf` | 3 `erf7`, 2 `pow` | 10 `erf7`, 4 `pow` | 18 `erf7`, 8 `exp` | 26 `erf7`, 12 `exp` |

1. A straight edge's profile at the distance to the shape (the form this record replaces).
2. Levien's formula as Vello and Impeller ship it: the shortest side's slab
   `erf((min_edge + d)/s) - erf(d/s)` over a power distance whose exponent and corner radius grow
   with σ, scaled by the long side's profile. It has no form for elliptical corners (Impeller
   refuses them), so those rows read it per axis.
3. Option 2 as the fraction `L(r) / L(0)` it says the rounding removes, times the exact sharp box,
   with the rows of option 4 for elliptical corners and corners past the short half side.
4. Wallace's row integration for every rounded corner: each row exact along the long side, eight
   midpoint rows across the short side within three σ, their Gaussian-weighted mean scaled by the
   exact mass of the shape's extent. A sharp box is the exact product of its edges.
5. A sampled profile texture, as Skia Graphite's `AnalyticBlurRenderStep` reads.

## Decision

Chosen: option 4, because it is the only option within 8.2 levels on every circular, quartic and
moderate elliptical corner, pills and circles included, with one route wherever an arc reaches.
Option 3 is 21.5 levels off on a pill, and the bench of the consequences below does not tell its
frame time from option 4's.

### §1 The frame

The shape is evaluated in its own axes scaled to device pixels: the local point times
`1 / |row of inv_linear|` per axis (`shadowFrameScale`), and its half extents and radii scaled
alike. σ is in device pixels (`device_blur_sigma`, the local σ times the map's longest column).

### §2 The routes

- A box whose corners are all sharp is the exact product of its edges:
  `¼ (erf((bx - x)/s) + erf((bx + x)/s)) (erf((by - y)/s) + erf((by + y)/s))` with `s = σ√2`, so
  a sharp corner far from the others is a quarter.
- A pixel of a rounded shape four sigma from every corner along one axis (`|x| + 4σ <= bx - rx` or
  `|y| + 4σ <= by - ry`, with the largest radii of the four) takes the product too. The arcs hold
  at most 3.2e-5 of its Gaussian's mass, under a hundredth of a level, so the two routes meet
  without a seam.
- Every other pixel of a rounded shape integrates rows (`rowIntegratedCoverage`). The rows run
  along the longer side (on a square, the side whose radii are larger), so a quarter turn of a
  shape samples the same rows mirrored. Each row is exact along it through the arcs its two ends
  cross: a corner's arc is an ellipse quadrant, or ADR-0231's quartic for a rounded superellipse,
  and a corner larger than the short half side (its neighbour smaller) reaches into the next
  quadrant like any other. Eight midpoint rows within three σ of the point, clipped to the shape,
  are weighted by the Gaussian; their weighted mean times
  `½ (erf((by - y)/s) + erf((by + y)/s))`, the exact mass of the shape's extent across the rows,
  is the coverage, so a point deep inside is lit 1.
- `erf7` is Vello's and Impeller's approximation, within 2.4e-4 of `erf`.

### §3 What the frame makes exact

Where the map's columns are orthogonal (a rotation or a reflection of a per-axis scale) the frame
is the device's up to a turn, the Gaussian stays isotropic in it, and §2 is the convolution
within the table's bound. A shear has no such frame: the frame turns the shear's acute and obtuse
corners into right angles. On a 40 by 24 rounded rectangle at σ 4 that costs 4.6 levels at a
shear of 0.1, 10.7 at 0.25, 20.4 at 0.5 and 35.6 at 1.

### §4 The inset shadow and the edge

An inset shadow lights its hole by §2: the hole is the silhouette shrunk by the spread, its radii
by the spread, moved by the offset. The distance field (`shadowShapeDeviceField`) draws only an
edge: a shadow of no blur, the mask styles other than the plain blur, and an inset shadow's outer
clip.

### Consequences

- Good, because a shadow is the convolution of its shape within the table's bound: a sharp corner
  is the product of its edges, a small box is lit by its own size, and a path's shadow
  (ADR-0428) and an analytic one draw the same rectangle.
- Good, because every pixel an arc reaches takes one route: no seam between radii, no quadrant
  rule, four independent corners and corners past the short half side alike, and a superellipse
  integrates its own arc.
- Good, because a wide shape's shadow costs four `erf7` a pixel over most of its area. In a frame
  of a scrolled list at 3840 by 2160 (full-width rows, each a card of radius 12 with a shadow of
  blur 6; DX12, the median GPU time of 120 frames, one run each), the product away from the
  corners takes the frame from 36.7 to 14.0 ms on an Intel UHD 770 and from 1.98 to 1.18 ms on an
  RTX 3070 Ti; the same cards without a shadow take 7.3 and 0.8 ms. In the `shadow_fill` group of
  `render_throughput` on the RTX 3070 Ti, 60 list rows of 920 by 28 at σ 3 take 193 µs where rows
  at every pixel took 387 µs, and ovals, which never take the product, 379 µs either way.
- Bad, because a pixel near a rounded corner evaluates 18 `erf7` and 8 `exp` where the distance
  form evaluated one `erf`, and so does every pixel of a shape neither of whose sides is eight σ
  longer than twice its largest radius along it. Measured with rows at every pixel, in
  `shadow_fill` (60 shadows of 160 by 120 at σ 12 on a 1920 by 1080 target, an RTX 3070 Ti through
  DX12, one run each), a frame of rounded rectangles took 465 µs against 258 µs for the distance
  form and 383 µs for option 3, and a frame of ovals 504 µs against 350 µs and 541 µs. The sharp
  rectangles, whose code options 3 and 4 share, took 343 and 218 µs: the host ran other builds, so
  a difference under about 60% is within its noise, and only the distance form's lead on rounded
  rectangles is past it.
- Bad, because a thin elliptical shape at σ below a pixel is
  17.5 levels off at its tip; twelve rows take that to 10.3 at 26 `erf7` and 12 `exp` a pixel.

### Confirmation

Tests of `crates/flui-engine/src/tests/shape_shadow_readback.rs` read the GPU's blur back against
a convolution computed in the test, within the tolerances that file names:

- `shape_blurs_match_the_convolution_of_each_shape`: rectangles, rounded rectangles and
  superellipses of a card and a chip, sharp corners, an oval, a pill, circles, a radius of 0.4 of
  the side, a superellipse a circular arc would miss, four unequal corners upright and turned, a
  turned non-uniform scale, a scale of 2 and a turned oval.
- `a_shapes_blur_is_carried_by_its_map` holds the bound under a stretch, a shear and a turned stretch.
- `a_rounded_shape_blurs_as_its_box_away_from_its_corners` holds that the product is not taken where
  an arc shows: it fails when the reach of §2 is one σ or one corner's radius is left out. Rows at
  every pixel pass it, since the two agree there.
- `a_point_deep_inside_a_blurred_shape_is_covered_fully` holds the extent's mass of §2.
- `an_inset_shadow_lights_its_hole_by_its_convolution` holds §4, upright and turned.
- `a_quarter_turn_turns_the_shadow` holds the rows' orientation.
- `path_shadow_readback::a_rectangle_spelled_as_lines_shadows_like_the_analytic_rectangle`
  holds the two routes of ADR-0428 to one rectangle.

The cost, and that the product is taken at all, is the `shadow_fill` group of
`crates/flui-engine/benches/render_throughput.rs`; no test holds either.

## Pros and cons of the options

### 1. A straight edge's profile at the distance

- Good, because it is one `erf` and the distance field the edge needs anyway.
- Bad, because it is no convolution: up to 148 levels off, a sharp corner a half, a small box
  lit as though it were wide.

### 2. Levien's formula

- Good, because it is three `erf7` and two `pow`, and the closed form Vello and Impeller ship.
- Bad, because it is 23 levels off on circular corners and has no form for elliptical ones (46
  to 106 levels read per axis).
- Bad, because its long-side pull, in Impeller's sign, treats a box's width and height apart, so
  a quarter turn moves the shadow (flutter#192189).

### 3. Levien's fraction of the exact box, rows for the rest

- Good, because a sharp box stays exact as a radius leaves zero, at 10 `erf7` and 4 `pow` a
  pixel of a circular corner.
- Bad, because a pill or a circle is 21.5 levels off, two formulas meet where a corner outgrows
  the short half side, and the quadrant rule picks one corner per quadrant.

### 4. Rows where a rounded corner reaches

- Good, because it is within 8.2 levels on circular, quartic and moderate elliptical corners, its
  mean error a sixth of option 3's on circular corners, with one route for any corner's arc.
- Bad, because a pixel of a rounded corner evaluates 18 `erf7` and 8 `exp` against option 3's
  10 and 4 `pow`.

### 5. A profile texture

- Good, because a texture fetch replaces the functions.
- Bad, because it needs a texture and a binding per σ class and per corner shape, which the
  instance pipeline has neither of, and an elliptical or quartic corner has no one-dimensional
  profile.

## More information

The table's sweep and §3's shear figures were computed by an `f64` model of each option against a
fine row-integrated convolution; the shader evaluates §2 in `f32`. Twelve rows are the next step
if a review of a shape finds eight too coarse, once the frame time allows it.
