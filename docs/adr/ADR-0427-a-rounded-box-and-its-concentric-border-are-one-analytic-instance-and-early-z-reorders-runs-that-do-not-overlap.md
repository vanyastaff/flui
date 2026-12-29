# ADR-0427: A rounded box and its concentric border are one analytic instance, and early-Z reorders runs that do not overlap

- **Status:** Accepted (2026-12-09)
- **Date:** 2026-12-09
- **Superseded-by:** [ADR-0489](ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)
  for which clipped runs §3 admits only,
  [ADR-0510](ADR-0510-the-runs-of-a-segment-have-one-order-and-every-pass-draws-in-it.md)
  for the order §3 batches the families in and which of its draws take a clipped pipeline only
- **Related:** [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md) (every pipeline
  here is built with the set, none on the frame path),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (a band's edges go through `fit_ring` like any ring),
  [ADR-0488](ADR-0488-a-sealed-segment-draws-each-run-with-the-last-of-its-kind-when-it-meets-no-draw-between-them.md)
  (how the runs of a segment are joined)
- **Revised:** 2026-12-28 (§1: how a circle and an oval reach the instance, and which square corners
  of a stroke are a band, and a fill bounded by both pairs of its sides; §3: the solid part
  of a rounded box); 2026-12-29 (§3: the letters' instance, and the draws of the ordered pass among
  the occluders, blend modes and filtered images with them)
- **Sources:** `google/skia@main src/gpu/graphite/geom/BoundsManager.h` and
  `src/gpu/graphite/render/AnalyticRRectRenderStep.cpp`; `zed-industries/zed@gpui-0.2.0
  crates/gpui/src/scene.rs` (`BoundsTree`, `Quad`)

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
- No pipeline is compiled on the frame path (ADR-0456): new variants are members of the set.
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
4. An uber-shader that also evaluates the shadow's blur ([ADR-0479](ADR-0479-a-shapes-blur-is-its-convolution-with-the-gaussian-integrated-row-by-row.md)) and four elliptical corners:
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

## Decision

Chosen: shape option 2 and order option 2, because they keep the rounded box's shader at one
distance field, need no new pass, and reorder only where the result cannot change.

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
- a stroked `draw_rrect` with a solid `SrcOver` paint, no dash and circular corners at most half the
  shorter side long, whose square corners, if it has any, meet in a round join or in a miter join
  whose limit admits a right angle (`√2`): the outer shape is the rounded box moved out by half
  the width, a mitred corner staying square. A bevelled square corner is a path.

A box whose corners are not all circular draws through `EllipticalRectInstance`, the light
variant beside `RectInstance` (`rect_elliptical.wgsl`), so a circular box keeps its one-radius
field. It carries four independent `(rx, ry)` corners and draws five forms:

- the fill of a solid `SrcOver` `draw_rrect`;
- a stroked `draw_rrect` that is no band, with a solid `SrcOver` paint and no dash (corners all
  rounded or a round join): its ink is every point within half the width of the contour,
  `|d| <= w/2`. The offset of an ellipse is not an ellipse, so no deflated box bounds it, and
  the field is the Euclidean distance on both sides of the contour: Chatfield's trig-free
  iteration finds an arc's nearest point, and inside the box beside a narrow corner the distance
  to the arc's tangent, since a point there can be nearer the arc than any side;
- a mitred stroke with a circular corner longer than half the shorter side (the top corners of a tall
  tab), as the ring between the box moved out and moved in by half the width;
- a solid `SrcOver` `draw_drrect` that is not the concentric band, when the inner shape provably
  nests in the outer one (`rrect_strictly_nests`): the outer box's coverage less the inner box's.
  A border whose inner radii are the outer ones less the width, sides inset by different widths
  and inner corners of their own all take it. A corner of the hole that a band leaves of the box's
  may be longer than the hole's side, which cuts the arc (`fitted_hole` in `rings.rs`). A ring that
  does not nest is the path of their difference, and so is one whose hole has such an arc and is
  under two device pixels on both axes;
- the band of a border whose sides differ, each side in its colour
  ([ADR-0561](ADR-0561-a-border-whose-sides-differ-is-one-band-and-each-pixel-takes-the-colour-of-its-nearest-side.md)).

A stroke is the band half its width out of the contour, drawn as a band is (`bandCoverage`), and
off the grid a stroke thinner than a pixel in a box too small for its two sides to stay apart is drawn as a
path (`band_sides_stay_apart`). A ring is its box's coverage less its hole's,
each box drawn as `subpixelShape` describes where it is thinner than a pixel. The instance grows to
148 bytes for the hole's insets and radii and the stroke's width. The stroke of an inverted box,
and a stroke whose width grid fitting or the cast to `f32` takes to zero, are drawn as paths, as is every other ring and stroke; the stroke of a box with a coordinate that is not
finite draws nothing, as its fill does. Shadows keep their own pipeline
([ADR-0479](ADR-0479-a-shapes-blur-is-its-convolution-with-the-gaussian-integrated-row-by-row.md)).
A circle or oval is a rounded box whose radius is half its side and draws through the same
instance (`RectInstance::disc`). Under a similarity it is a box in device pixels, so the early-Z
pass draws it as it draws a rounded box, under a rounded clip too; under any other map it is the
unit circle and the map stretches it, whose coverage `discCoverage` in `sdf.wgsl` takes chord by
chord where it is under two pixels thick.

A fill covers no more of a pixel than either pair of its sides leaves, measured on the screen, nor does a
band at least a pixel wide across every side, its hole taking no more than its own sides leave
(`sideCoverage` in `sdf.wgsl`, for circular, elliptical and superellipse corners).
The field names the side nearest in the box's own units, which under a skew or an uneven scale may
lie farther on the screen than the other: beside a corner its coverage alone drew the pixel whole.
Under any other map the two agree. A band asks which map it is (`isUneven`), since two edges cost it
more, and the early-Z shader, whose boxes are all upright, holds nothing of the sides.

### §2 Arcs read the clip table

`ArcInstance` carries `clip_id: u32` (the pad it had), the arc pipeline uses the clipped shape
layout `[viewport, empty, clip_table]`, and `arc_instanced.wgsl` multiplies
`clipAlphaFromTable`, as every other instanced shape does.

### §3 Early-Z batches families in a topological order of their overlaps

`try_flush_segment_early_z` draws the opaque rectangles front to back, then each translucent
family (rounded boxes, bands and circles, glyphs, linear gradients, shadows) as one batch.
`BatchOrder` scans the runs in paint order; a run whose device bounds meet an earlier run of
another family records that the other family's batch draws before its own. The batches draw in a
topological order of those edges, ties broken by first appearance. When two families must each
draw before the other, or past `MAX_REORDERED_RUNS` runs, the segment takes the ordered path.
Shadows are a family whose depth rides in `ShadowInstance`'s second flag word (zero outside
early-Z), drawn by `shadow_z` from the same shader.

An opaque rounded box or circle that no slot may cut hides what lies beneath it as a rectangle
does: its solid part, the box inset at each side by `r (1 - 1/√2)` of the longer corner there and
taken in to whole pixels (`solid_part`, `replay/flush/early_z.rs`), joins the opaque rectangles one
step of depth nearer than the box. So what stands under that part of a card, a dialog or a menu, its
own shadow included, is not shaded, and of the box itself only what lies outside the part is. A part
of which the scissor leaves under 1024 pixels is left out, since it hides less than its vertices cost,
and so is that of the first box painted, which has nothing beneath it.

A segment that also holds draws without an instance of the pass's own (an image, a path's tiles, an
arc, an elliptical or turned box, a radial or sweep gradient, turned text, a gradient or a shadow
under a rounded clip, a draw read through a mask) is drawn in the same pass (`take_occluder_depth`).
Such a draw goes by the ordered pass's pipeline in a twin that tests the depth and writes none
(`PassDepth::Tested`), and its place among the occluders is the depth range of the viewport, which
puts all of its fragments at one depth, so its instances and shaders are the ordered pass's. Changing
the pipeline costs what a run costs there, so the pass is taken where the opaque boxes after the first
add up to a 32nd of the attachment and at least 4096 pixels (`hides_enough`, an estimate: it does not ask
what lies under each); a segment of compact instances alone, a box among them, takes it from four boxes or
two runs on.
Of a run of boxes in which compact ones and others alternate, what follows the fourth change is one draw,
whose opaque boxes hide only what is painted before it. The ordered pass
keeps a segment that holds a draw at four samples, a mesh, a shader fill or a draw whose coverage its
blend mode keeps apart (`Plus` over a smooth edge). A quad mixed with a copy of what is under it ends the
pass to take the copy (ADR-0429 §4): the occluders are those of the runs before the first such quad, and what
follows is drawn in order. Another blend mode or an image's filter changes nothing: a
pixel an opaque box covers ends in the colour of that box, whatever was mixed there. Dropping what is hidden before it is sent was the
alternative: it saves the vertices as well, but only of a draw that lies wholly under one box, which a
shadow under its card does not.

A clipped run has compact draws when its scissor or its slot is the clip
([ADR-0489](ADR-0489-a-draw-under-one-rounded-clip-is-cut-by-the-slot-it-carries-in-every-pass.md)):
its chain is rectangles on whole pixels its instances' scissors hold, with at most one rounded
shape among them, which its instances' `clip_id` names. A clip table entry carries both semi-axes of
each corner (`ClipSlot`), so the table names any rounded rectangle with positive area up to 2^62
across, circular or elliptical. A box without area installs no entry, so its run has no compact
draws. Compact rounded instances and letters carry `clip_id` and their scissor, packed as
four `u16` attachment texels, which the vertex shader applies by clamping the quad; a segment
with a clip table draws them with the clipped Z variants, and an unclipped segment keeps the
unclipped ones, so the common case pays no clip arithmetic.

A letter of ordinary text (`GlyphInstance`, 28 bytes: a whole device pixel, a size and a place in the
atlas in texels, a colour of 16 bits a channel, its page and its slot) is one the pass can always draw:
to it the pass adds a depth and the scissor (`CompactGlyphInstance`, 40 bytes). A paragraph one glyph
of which is mapped, read off a distance field or in a gradient is `PlacedGlyphInstance`s of 80 bytes, a
run of its own kind that goes by its twin among the occluders
([ADR-0509](ADR-0509-a-text-is-filled-with-a-colour-or-a-gradient-and-the-glyph-pipeline-draws-both.md) §5).

### §4 A stroke's miter limit is the paint's

`Paint::stroke_miter_limit` (default 4.0, the Flutter and SVG default) reaches Lyon with SVG's
meaning, as ADR-0455 §3 states: a limit of 1 or less bevels every join and a non-finite limit
fails the stroke.

### Consequences

- Good, because 100 cards draw in at most four calls with no tessellation (held below).
- Good, because a rounded rectangle's shader gains one flat varying; the shadow's registers stay
  in the shadow pipeline.
- Bad, because `RectInstance` grows by 4 bytes on every rectangle, compact rounded instances by
  16, and an elliptical fill carries the 52 bytes of a ring
  and a stroke it does not use.
- Bad, because a fragment in an elliptical corner's radius box, or inside the box level with
  one, runs three steps of the nearest-point iteration for each such corner, in the clip table's
  elliptical field too.
- Bad, because a segment with more than `MAX_REORDERED_RUNS` translucent runs, or whose overlaps
  make two families each draw before the other, still draws run by run.
- Bad, because a segment holds at most 159 distinct clips (`MAX_SEGMENT_CLIPS`), so 200 cards
  that each clip their content span two segments and draw in up to eight calls.
- Neutral, because the scan is quadratic in runs up to its bound; a grid replaces it if a scene
  shows the bound in a profile.

### Confirmation

- `hundred_material_cards_draw_in_four_calls_without_tessellation`
  (`crates/flui-engine/src/tests/card_batching.rs`) counts `GpuWork::draws` and the
  tessellator's calls for 100 cards of shadow, fill, border and title, with titles unclipped
  and clipped to their cards.
- In the same file, `interleaved_families_that_overlap_keep_paint_order` reads back a cycle of
  overlaps drawn in paint order, `a_family_batches_after_the_family_it_is_painted_over` a family
  whose batch moves after its first appearance, and `interleaved_families_apart_batch_once_each`
  counts one call per family.
- `a_solid_part_hides_what_is_under_it_and_changes_no_pixel`
  (`crates/flui-engine/src/painter/tests/solid_parts.rs`) reads a stack of boxes back from the
  early-Z pass and from the ordered one, and holds the depth of each solid part between its box and
  the next.
- `every_kind_beside_a_card_is_drawn_in_its_pass_and_changes_no_pixel` and
  `the_kinds_follow_each_other_in_one_pass` (`crates/flui-engine/src/painter/tests/among_occluders.rs`)
  read back each kind of draw the pass takes beside a card that hides some of it, and all of them
  together, from this pass and from the ordered one, but for a picture in Y'CbCr, whose twin only the
  warm-up's tests build.
- `concentric_borders_match_the_area_oracle` (`crates/flui-engine/src/tests/aa_oracle.rs`)
  compares concentric bands, circular corners, under a rotation and a non-uniform scale, against
  the 8x8 supersampled oracle.
- `a_mitred_stroke_of_circular_and_square_corners_keeps_its_vertices`
  (`crates/flui-engine/src/tests/elliptical_stroke_readback.rs`) reads back mitred strokes of boxes
  with square corners against their exact ink, and
  `a_stroke_with_a_square_corner_is_one_instance_unless_its_join_cuts_the_corner` holds which joins,
  limits and corners are one instance.
- `crates/flui-engine/src/tests/elliptical_stroke_readback.rs` reads back a stroke
  (`an_elliptical_stroke_covers_the_points_within_half_its_width_of_the_contour`), a border
  (`an_elliptical_border_is_the_outer_box_less_the_inner_one`) and a ring with unequal sides and
  corners (`a_ring_with_unequal_sides_and_corners_is_the_outer_box_less_the_inner_one`) of a box
  with four independent corners, one square, at four pixel phases, upright, under a non-uniform
  grid scale, turned and turned under a non-uniform scale, against the exact contour in `f64`,
  and the same hard-edged (`a_hard_edged_stroke_and_ring_cover_the_pixels_whose_centres_are_ink`),
  under a scissor and a rounded clip (`a_clipped_elliptical_stroke_covers_the_clip_less_the_rest`,
  `a_clipped_elliptical_ring_covers_the_clip_less_the_rest`), and one, two and 0.4 device pixels
  wide on the grid (`thin_elliptical_borders_land_where_the_grid_fits_their_edges`);
  `an_elliptical_fill_covers_its_box`, `an_elliptical_clip_cuts_at_its_box`,
  `an_elliptical_gradient_fill_covers_its_box` and
  `an_eccentric_stroke_covers_the_points_within_half_its_width_of_the_contour` read the corner
  field back through the fill, the clip, a gradient and a stroke, on corners up to 31:1;
  `elliptical_strokes_and_nested_rings_draw_as_one_instance` and
  `draws_an_elliptical_instance_cannot_draw_keep_their_routes` hold which strokes and rings are
  one instance and which a path.
- `several_rounded_clips_in_a_frame_cut_at_their_own_corners`
  (`crates/flui-engine/src/painter/tests/rounded_clip.rs`) reads back three clipped cards a frame
  against their contours and counts the masks: none for a rounded rectangle the table names,
  one a card for any other; `a_rounded_clip_installs_the_slot_of_its_shape`
  (`crates/flui-engine/src/record/state_stack.rs`) holds which shapes those are.
- `arc_reads_its_rounded_clip_from_the_table` (`crates/flui-engine/src/painter/tests.rs`) holds
  §2. §4 gets a stroke readback of a sharp join under a limit below its miter ratio when it is
  built ([`docs/gaps.md`](../gaps.md)).
- The `const` size assertions on `RectInstance`, `ArcInstance` and the compact instances.
