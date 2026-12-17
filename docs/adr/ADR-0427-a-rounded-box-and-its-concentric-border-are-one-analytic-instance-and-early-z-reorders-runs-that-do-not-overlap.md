# ADR-0427: A rounded box and its concentric border are one analytic instance, and early-Z reorders runs that do not overlap

- **Status:** Accepted (2026-12-09)
- **Date:** 2026-12-09
- **Related:** [ADR-0420](ADR-0420-a-contexts-worker-builds-every-keyed-pipeline-ahead-of-the-frames.md) (every pipeline
  here is built with the set, none on the frame path),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (a band's edges go through `fit_ring` like any ring)
- **Sources:** `google/skia@main src/gpu/graphite/geom/BoundsManager.h` and
  `src/gpu/graphite/render/AnalyticRRectRenderStep.cpp`; `zed-industries/zed@gpui-0.2.0
  crates/gpui/src/scene.rs` (`BoundsTree`, `Quad`); for the shadow (§5): Raph Levien, "Blurred
  rounded rectangles" (2020); `flutter/flutter@5605b71427f1`
  `engine/src/flutter/impeller/entity/contents/solid_rrect_like_blur_contents.cc`,
  `impeller/compiler/shader_lib/impeller/rrect.glsl` and `impeller/entity/shaders/rsuperellipse_blur.frag`;
  flutter#192189; `linebender/vello@237b71a3e096`
  `vello_gpu_shaders/shaders/helpers/blurred_rounded_rect.wesl` and `vello_common/src/encode.rs`;
  Evan Wallace, "Fast Rounded Rectangle Shadows" (madebyevan.com); Skia Graphite's
  `src/gpu/graphite/render/AnalyticBlurRenderStep.cpp`

## Context and problem statement

A Material card paints a box shadow, a rounded fill and a uniform border (`BoxDecoration`,
`crates/flui-painting/src/styling/box_decoration_paint.rs`). On main the shadow is one analytic
instance (`shadow.wgsl`) and the fill one `RectInstance`, but the border is a `draw_drrect` that
Lyon tessellates on the CPU each frame, and a stroked rounded rectangle tessellates too. The
ordered replay draws one call per run, and a card list alternates shadow, rect, tessellation and
glyph runs, so 100 cards cost about five draws each (501 measured with the band and the
reordering below turned off). The early-Z path
(`crates/flui-engine/src/replay/flush/early_z.rs`) that could batch them refuses a segment as soon
as a family's runs come back after another family (`seen_family`) and refuses every segment with a
clip table, even when the interleaved runs never touch and the clip is one `ClipRRect`. Arcs read
clips only through the coverage mask: `ArcInstance` has no `clip_id`. Which shape and which
ordering rule let a card list draw in a handful of calls with no CPU tessellation, without
raising the register cost of the common rectangle on tiling mobile GPUs?

## Decision drivers

- Paint order is the contract: a reordered draw is exact or it is not reordered.
- The fragment shader of the most common primitive (a rounded box) keeps its register count: a
  border adds one flat varying and two ALU operations, not a second distance field.
- No pipeline is compiled on the frame path (ADR-0420): new variants are members of the set.
- Every walk the replay adds per frame is bounded, and a warm frame allocates nothing
  (`warm_frame_allocations`).
- Edges of a band land where a fill at the same coordinate lands (ADR-0425 §4).

## Considered options

For the shape:

1. Tessellate borders and strokes with Lyon (main).
2. One rounded-box SDF instance with a band width: the fill evaluates `d`, a border evaluates
   `abs(d + w/2) - w/2` over the outer shape. GPUI's `Quad` draws background and border in one
   fragment shader; Skia Graphite's `AnalyticRRectRenderStep` draws fills and strokes of rounded
   rectangles from one instance layout.
3. A border pipeline of its own beside the fill pipeline: a second family breaks every card's run
   in two.
4. An uber-shader that also evaluates the shadow's convolution and four elliptical corners:
   one family fewer, but every rectangle pays the shadow's registers, which lowers occupancy on
   tiling GPUs where the rectangle is most of the fragments.

For the order:

1. Refuse a family that comes back (main).
2. Compressed painter's order over families: each meeting of two runs of different families
   orders their batches, and the batches draw in a topological order of those constraints.
   Graphite's `BoundsManager` gives each draw the highest order of the draws it overlaps plus
   one, and GPUI's `BoundsTree` does the same per primitive; draws of equal order batch freely.
   With one batch per family the orders collapse to a graph of at most five nodes.
3. The same rule over a grid or an R-tree (Graphite's `GridBoundsManager`): sublinear per run,
   at the cost of a structure kept per segment. A brute-force scan over at most
   `MAX_REORDERED_RUNS` runs is cheaper at the sizes a segment reaches and falls back above it.
4. A compute rasterizer that resolves every primitive's coverage in one dispatch (Vello): no
   draw-call count at all, but no WebGL2 target, and a second renderer to keep exact.

For the blur of a shape (a drop shadow, an inset shadow's hole, a `MaskFilter` blur), measured
against the convolution over σ 0.5 to 20, sides 4 to 100, radii from a tenth of the short half
side to all of it, at 289 points a shape out to three σ, as the largest error in levels of 255:

| Shape | Option 1 | Option 2 | Option 3, 8 rows | §5 |
|-------|----------|----------|------------------|----|
| Rectangle | 142.7 | 16.9 | 0.7 | 0.1 |
| Circular corners | 147.5 | 23.3 | 7.2 | 21.5 |
| Superellipse corners | | 19.0 | 11.5 | 12.7 |
| Elliptical corners, sides up to 2.5:1 | | 45.6 | 8.0 | 8.0 |
| Elliptical corners, thinner | | 106.3 | 17.3 | 17.3 |

1. `0.5 - 0.5 erf(d / (σ√2))` of the distance `d` to the edge (main before): a straight edge's
   profile everywhere, so a sharp corner gets a half where the convolution gives a quarter and a
   box near σ in size is lit as though it were wide.
2. Levien's formula as Impeller and Vello ship it: two `erf` terms, the shortest side's slab over
   a power distance whose exponent and corner radius grow with σ. It has no form for elliptical
   corners (Impeller refuses them), so those rows read it per axis (radius and clamp per axis,
   the box's distance as a floor); the superellipse row adds §5's superellipse terms and leaves
   out its rectangle ratio.
3. Wallace's row integration: exact along one axis, midpoint rows along the other. Any corner arc
   takes it, and it is the most accurate here, at about twice the transcendental operations of
   §5's circular path; with 4 rows it reaches 15.8 levels on circular corners and 34.7 on
   superellipses.
4. A sampled profile texture, as Skia Graphite's `AnalyticBlurRenderStep` reads: a texture and a
   binding per σ class, which the instance pipeline has neither of.

## Decision

Chosen: shape option 2 and order option 2, because they keep the rounded box's shader at one
distance field, need no new pass, and reorder only where the result cannot change. The blur of
a shape is §5, which column 4 measures.

### §1 One rounded-box instance draws fills and concentric bands

`RectInstance` gains `stroke_width: f32` (84 bytes, `const` size assertion). Zero is a fill; a
positive width `w` is the band `abs(d + w/2) - w/2` of the outer shape, which covers
`-w <= d <= 0`. Because `sdRoundedBox` is exact inside a rounded box, the level set `d = -w` is
the rounded box whose radii are `max(r - w, 0)`, so the band is exactly the ring between the
outer shape and the outer shape deflated by `w`. The recorder routes there:

- a `draw_drrect` with a solid `SrcOver` fill whose outer corners are circular and whose inner
  shape is the outer one deflated by one width on every side (a uniform `BoxDecoration` border);
  on the grid both shapes go through `fit_ring` and the band is taken only when the four fitted
  insets are equal in local units;
- a stroked `draw_rrect` with a solid `SrcOver` paint, no dash, circular corners that are all
  rounded or a round join: the outer shape is the rounded box inflated by half the width.

Every other ring keeps its route. Shadows keep their own pipeline (§5). A circle or oval
is a rounded box whose radius is half its side and draws through the same instance, and an
eccentric `DRRect` with four independent elliptical radii is a light variant beside it; both are
listed in [`docs/gaps.md`](../gaps.md) until built.

### §2 Arcs read the clip table

`ArcInstance` carries `clip_id: u32` (the pad it had), the arc pipeline uses the clipped shape
layout `[viewport, empty, clip_table]`, and `arc_instanced.wgsl` multiplies
`clipAlphaFromTable`, as every other instanced shape does.

### §3 Early-Z batches families in a topological order of their overlaps

`try_flush_segment_early_z` draws the opaque rectangles front to back, then each translucent
family (rounded boxes and bands, circles, glyphs, linear gradients, shadows) as one batch.
`BatchOrder` scans the runs in paint order; a run whose device bounds meet an earlier run of
another family records that the other family's batch draws before its own. The batches draw in a
topological order of those edges, ties broken by first appearance. When two families must each
draw before the other, or past `MAX_REORDERED_RUNS` runs, the segment takes the ordered path.
Shadows are a family whose depth rides in `ShadowInstance`'s second flag word (zero outside
early-Z), drawn by `shadow_z` from the same shader.

A clipped run is admitted when no coverage mask is needed: its clip chain is a pixel-exact
rectangle its instances' scissors hold, or one intersecting rounded rectangle its instances'
`clip_id` names. A clip table entry carries both horizontal and vertical semi-axes per corner
(`radii`, `radii_y`), so the table names any finite rounded rectangle with positive area,
circular or elliptical (`RRECT` or `RRECT_ELLIPTICAL`). A box without area installs no entry,
and its segment takes the ordered path. Compact rounded and glyph instances carry `clip_id` and their scissor, packed as
four `u16` attachment texels, which the vertex shader applies by clamping the quad; a segment
with a clip table draws them with the clipped Z variants, and an unclipped segment keeps the
unclipped ones, so the common case pays no clip arithmetic.

### §4 A stroke's miter limit is the paint's

`Paint::stroke_miter_limit` (default 4.0, the Flutter and SVG default) reaches Lyon with SVG's
meaning, as ADR-0455 §3 states: a limit of 1 or less bevels every join and a non-finite limit
fails the stroke.

### §5 A shape's shadow is its convolution with the Gaussian

`shadow.wgsl` blurs a rectangle, a rounded rectangle, an oval and a rounded superellipse by an
isotropic Gaussian of `σ` device pixels, in the shape's axes scaled to device pixels: a local
axis is scaled by `1 / |row of the inverse linear map|`, so the distance to each face is exact
under any affine map and the frame is exact (the Gaussian stays isotropic) when the map's columns
are orthogonal: rotation, reflection and per-axis scale. A skew keeps the faces exact and
approximates the corners. With `s = σ√2`, `erf7` (Vello's and Impeller's, 2.4e-4) and the box's
half extent `b`:

- A sharp box is the exact product of its edges:
  `¼ (erf((bx - x)/s) + erf((bx + x)/s)) (erf((by - y)/s) + erf((by + y)/s))`, so a sharp corner
  far from the others is a quarter.
- Circular corners (each corner's `rx` and `ry` within 1e-3 of each other in the frame) take
  Levien's formula `scale (erf((2 r_max + d)/s) - erf(d/s))` with Vello's parameters: `r_max` the
  short half side, `r0 = min(hypot(r, 1.15 s), r_max)`, `r1 = min(hypot(r, 2 s), r_max)`, the
  power distance `d` of exponent `2 r1 / r0`, and `scale = ½ erf((long half side - ½ cut r̄)/s)`.
  `r` is the corner of the point's quadrant and `r̄` the mean of the four. The result multiplies
  the exact sharp box by `min(L(r) / L(0), 1)`, the fraction the formula says the rounding
  removes, so a box is exact as its radius leaves zero and the formula's own error on the box's
  middle cancels: the mean error over the sweep is 0.4 of a level against 0.8 for the formula
  alone. Vello and Impeller also pull the long side in by `1.25 s (exp(-(bx/s)²) - exp(-(by/s)²))`;
  under the ratio that term moves the sweep's largest error by a tenth of a level, so it is left
  out, and the formula is symmetric in its axes: a quarter turn of a shape turns its shadow,
  which Impeller's sign of the pull breaks (flutter#192189).
- A rounded superellipse corner (ADR-0231's quartic arc) takes the same formula with its
  exponent raised by `2 r² / (r² + 4 s²)`, which reaches the arc's own 4 once the radius
  outgrows the blur, and `cut = 0.17` where a circular corner has 0.5: a quartic corner removes
  a third of a circular one's area. Impeller instead adds a retraction measured on its own
  superellipse, whose degree varies with the side; FLUI's degree is fixed, so the exponent
  carries it.
- Elliptical corners, an oval among them, have no form in Levien's formula, and neither has a
  corner larger than the short half side (its neighbour smaller, so it reaches into the next
  quadrant, as a 56-pixel corner of a 64-pixel box does); they take Wallace's row integration:
  eight midpoint rows across the shorter side within three σ, each exact along the longer side
  through the corner arcs its two ends cross. The rows run along the longer side, so a turned
  shape samples the same rows.

The largest error of each route is the last column of the table above: 0.1, 21.5, 12.7 and 8.0
to 17.3 levels of 255, at a small σ on the tip of a thin shape. On the shapes
`shape_blurs_match_the_convolution_of_each_shape` draws it is 7.3 levels, where the old field
was 52 to 135 on its rectangles and rounded rectangles. A plain blur (`MaskFilter` `Normal`, a drop shadow) evaluates no distance field;
the field draws the shape's own edge for the other mask styles, a shadow of no blur and an
inset shadow's outer clip. An inset shadow lights its hole by the same convolution.

### Consequences

- Good, because 100 cards draw in at most four calls with no tessellation (held below).
- Good, because a rounded rectangle's shader gains one flat varying; the shadow's registers stay
  in the shadow pipeline.
- Bad, because `RectInstance` grows by 4 bytes on every rectangle, compact rounded instances by
  16 and compact glyph instances by 12.
- Bad, because a segment with more than `MAX_REORDERED_RUNS` translucent runs, or whose overlaps
  make two families each draw before the other, still draws run by run.
- Bad, because a segment holds at most 63 distinct clips (`MAX_SEGMENT_CLIPS`), so 100 cards
  that each clip their content span two segments and draw in up to eight calls.
- Neutral, because the scan is quadratic in runs up to its bound; a grid replaces it if a scene
  shows the bound in a profile.
- Good, because a shadow is the convolution of its shape to the bound §5 measures, and the
  analytic rectangle and the path shadow of ADR-0428 cast one shadow, corners included.
- Bad, because a rounded corner's shadow evaluates two Levien terms and the sharp box, about ten
  `erf7` per pixel where the field took one `erf`, and an elliptical corner sixteen; no frame time
  is measured until the shader timing of the engine-capabilities spec lands. Rows on every
  rounded corner would be about twice as accurate on circular ones at about twice the cost.
- Bad, because a skewed shape's corners are approximate, and a radius that turns a corner from
  circular to elliptical switches route, which moves a pixel by at most the two routes' errors.

### Confirmation

- `hundred_material_cards_draw_in_four_calls_without_tessellation`
  (`crates/flui-engine/src/tests/card_batching.rs`) counts `GpuWork::draws` and the
  tessellator's calls for 100 cards of shadow, fill, border and title, with titles unclipped
  and clipped to their cards.
- In the same file, `interleaved_families_that_overlap_keep_paint_order` reads back a cycle of
  overlaps drawn in paint order, `a_family_batches_after_the_family_it_is_painted_over` a family
  whose batch moves after its first appearance, and `interleaved_families_apart_batch_once_each`
  counts one call per family.
- `concentric_borders_match_the_area_oracle` (`crates/flui-engine/src/tests/aa_oracle.rs`)
  compares concentric bands, circular corners, under a rotation and a non-uniform scale, against
  the 8x8 supersampled oracle.
- `several_rounded_clips_in_a_frame_cut_at_their_own_corners`
  (`crates/flui-engine/src/painter/tests/rounded_clip.rs`) reads back three clipped cards a frame
  against their contours and counts the masks: none for a rounded rectangle the table names,
  one a card for any other; `a_rounded_clip_installs_the_slot_that_is_its_shape`
  (`crates/flui-engine/src/record/state_stack.rs`) holds which shapes those are.
- `arc_reads_its_rounded_clip_from_the_table` (`crates/flui-engine/src/painter/tests.rs`) holds
  §2. §4 gets a stroke readback of a sharp join under a limit below its miter ratio when it is
  built ([`docs/gaps.md`](../gaps.md)).
- The `const` size assertions on `RectInstance`, `ArcInstance` and the compact instances.
- `shape_blurs_match_the_convolution_of_each_shape`
  (`crates/flui-engine/src/tests/shape_shadow_readback.rs`) reads back a 40 by 40 card at σ 12
  and a 10 by 10 chip at σ 8, each sharp, rounded and superellipse, a sharp-cornered box and an
  oval against the convolution computed in the test, within 9 levels; `a_quarter_turn_turns_the_shadow`
  holds a 48 by 20 rounded rectangle, superellipse and oval to the same pixels upright and turned.
  `a_rectangle_spelled_as_lines_shadows_like_the_analytic_rectangle`
  (`path_shadow_readback.rs`) holds the analytic rectangle to the path shadow's convolution at
  every pixel. `inset_box_shadow_renders_per_corner_rotated_and_bordered_in_single_pass`
  (`inset_shadow_readback.rs`) lights a hole whose one corner is larger than its short half side.
