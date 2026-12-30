# ADR-0520: A path's solid stroke is the tiles of its outline

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-30 (§1: under any lean, and in a mode mixed with a copy, as ADR-0512 §4 has it),
  2026-12-28 (§1: a stroke without anti-aliasing is tiles of whole pixels)
- **Supersedes:**
  - [ADR-0512](ADR-0512-a-paths-solid-fill-is-tiles-of-its-contour-covered-by-area-at-one-sample.md)
    §4 only, and only its rule that a stroke is drawn as before
  - [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md)
    §4 and §5 only, and only for the strokes §1 below draws as tiles: that such a stroke is
    tessellated and draws in a four-sample pass, and that one thinner than a pixel is widened to a
    pixel with its alpha scaled
- **Related:** [ADR-0515](ADR-0515-the-fills-of-a-frame-are-tiles-while-their-pieces-cost-less-than-a-four-sample-pass.md)
  (the route of a frame, which strokes now share with fills),
  [ADR-0481](ADR-0481-a-stroke-whose-blend-is-not-idempotent-tests-and-writes-a-monotonic-per-draw-depth-step-in-its-pass.md)
  (how a stroke of `lyon`'s triangles covers once, for what still draws from them),
  [ADR-0455](ADR-0455-paint-carries-mask-blur-miter-limit-and-point-cap-shape.md) §3 (the miter
  limit), [ADR-0098](ADR-0098-owned-f64-geometry-values.md) §6 (a hairline is one device pixel)
- **Sources:** `linebender/kurbo` 0.13.1 `src/stroke.rs`; `linebender/vello@b14c41d`;
  Raph Levien and Arman Uguray, [*GPU-friendly Stroke Expansion*](https://arxiv.org/abs/2405.00127)
  (2024); Diego Nehab, [*Converting stroked primitives to filled primitives*](https://w3.impa.br/~diego/publications/Neh20.pdf)
  (2020)

## Context and problem statement

A solid fill of a path is tiles of its contour at one sample (ADR-0512). A stroke is not: `lyon`
cuts it into triangles, which are smooth only in a four-sample pass, and whose joins and caps
overlap, so a translucent one also takes a depth attachment (ADR-0481). One stroked line, circle or
arc therefore costs a frame the pass the fills no longer open: 1.0 to 1.35 ms at 1920 by 1080 on a
UHD 770 (ADR-0515). A progress ring that turns pays it every frame.

A stroke is the region within half its width of a path. How is it drawn at one sample?

## Decision drivers

- One sample, no depth, and more than four levels at an edge.
- Joins, caps, the miter limit and dashes stay what the painting vocabulary says they are.
- A stroke that crosses itself blends once.
- A stroke moved, turned or zoomed inside a scale of two is not cut again.
- One shader, one cache and one set of pages for fills and strokes.

## Considered options

1. `lyon`'s triangles at four samples with a depth step (the state before).
2. The outline of the stroke, made on the CPU and drawn as a fill by the non-zero rule.
3. A shader that takes the distance to the pieces of the centre line, listed in tiles.
4. The outline expanded in a compute shader.

## Decision

Chosen option: 2. A stroke becomes a fill the engine draws already, and everything ADR-0512 and
ADR-0515 say of a fill holds for it: the area at one sample, the placement by a 40-byte instance,
the bound of a frame.

### §1 Which strokes

`DrawBatcher::draw_path` draws a stroke as tiles under the conditions of ADR-0512 §4 for a fill:
solid, without `Paint::shares_edges` or without anti-aliasing, in a mode ADR-0512 §4 draws a colour in as tiles,
under a transform that leaves it an area. What the tiles refuse is
drawn by `lyon` as before. A stroke without anti-aliasing has whole pixels, and one thinner than a pixel is
widened to a pixel with its alpha scaled, since at its own width it would miss pixels (ADR-0512 §4).

A shape whose own instance does not draw its stroke is a path: a circle, an oval, an arc, a
rectangle or a rounded rectangle with a dash, a bevel or another blend, a line in another blend
mode or dashed. So are the fills of a rounded rectangle, a circle, an oval and an arc no instance
draws. A solid `SrcOver` line without dashes stays the analytic quad of ADR-0425.

The stroke of a rectangle under a miter or a round join is a ring, the box moved out and in by half
the width, and one instance where one covers it (ADR-0427 §1). Where none does, it is the path of
the ring's two contours (`ring_path`), as a ring of `draw_drrect` is, if both its edges go through
the grid; between pixels it is the stroke of the rectangle's path, which §3 and §5 keep whole when it
is thinner than a pixel. The hole of a ring's path runs against the box around it, so that in a pixel
both edges cross its area is taken away; under the even-odd rule the two areas would add up before
the rule is applied.

The dashes of a circle begin at its rightmost point, as SVG has it and as those of an oval did,
where `lyon`'s circle began at its leftmost.

### §2 The outline is made in tile space

`StrokeOutliner` (`record/path_tiles/stroke.rs`) takes the path from the start of its first contour
in tile units, cuts its dashes there with the walk the triangles use (`DashCut`), and walks the
contours by points and their normals (`stroke/expand.rs`), a curve in even steps that keep both
edges of the stroke within the error the tiles flatten a curve with. The width, the pattern and its
phase are taken into the same units. So the outline is as exact for a path far from the origin as
for one at it, and one outline serves every transform of an entry's octave.

The outline winds the same way round every part of the stroke, so by the non-zero rule a crossing, a
join and a cap over a cap are covered once. Where a contour turns tighter than half the width, the
edge on its inner side would run backwards and be taken off the rest: a circle of radius 5 stroked 14
wide would have a hole. The edge goes there by the points where neighbouring normals cross, the
contour's evolute, as Levien and Uguray show, and at a corner whose sides are too short by the corner
itself. What the normals pass over beyond their crossings is nearer to another part of the contour,
which covers it, unless the nearest is an end or a corner that is not round. A contour with such an
end or corner gets that part as polygons of their own, so a curve is stroked as its straight pieces
are. `kurbo::stroke_with` leaves that hole, and its joins are round to an error that grows with the
width, so it is not used.

A contour that goes nowhere is a dot of its cap, a disc or a square, as SVG has it.

### §3 A stroke is drawn at its true width

An area is exact below a pixel, so a stroke of a quarter pixel gives the pixels it passes a quarter
between them and needs no widening. A stroke of no width is a hairline, one device pixel wide at
the exact scale it is drawn at, and its entry is keyed by that width.

### §4 The key

The entry of a stroke is keyed as that of a fill, by the path's commands from its anchor and the
scale, and by its width, caps, joins, miter limit and dash pattern.

### §5 In a frame drawn from triangles

A frame past the bound of ADR-0515 draws its strokes from triangles too: those of the outline,
filled, in the space of the tiles. They overlap nowhere, so they take no depth step. Four samples lose
a line that passes between them, so a frame that holds a stroke that may be thinner than half a pixel stays
tiles whatever its pieces cost (`PathCache::cut_tile_mesh`).

### Consequences

- Good, because a frame of strokes under the bound of ADR-0515 costs the GPU 0.35 to 0.85 of the four-sample
  frame of the same strokes. At 1920 by 1080 in Direct3D 12, tiles against triangles, on a UHD 770 and an
  RTX 3070 Ti: a progress ring of 48 px 707 against 1985 and 42 against 101 microseconds, a line chart 899
  against 2009 and 50 against 106, forty dashed shapes of 200 px 1741 against 2104 and 88 against 116.
- Good, because a frame of fills, strokes and dashes opens no four-sample pass: the heavy frame of
  `perf.rs`, 450 paths and a backdrop blur, has none, where it had one.
- Good, because a stroke has the 256 levels of a fill, and one thinner than a pixel keeps its place
  within the pixel, where a widened one blurred it over two.
- Good, because the closed shapes no longer have tessellations of their own that are cut again in each
  frame: they share the path cache.
- Bad, because the areas of a contour's edges are added before the rule is applied. Where a stroke
  crosses itself inside one pixel, that pixel takes the sum of its parts: two lines of half a pixel
  that cross in one pixel cover three quarters of it and are drawn as the whole. A crossing wider than a
  pixel is off only at its corners. The largest excess found is 0.4 of a pixel, at a cusp; no pixel
  is given less than its share.
- Good, because rows of rectangles with borders are one draw, where each border was cut into triangles in
  each frame, and a ring thinner than a pixel is off its area by at most a sixteenth, where it was off by a quarter.
- Bad, because an outline lists about twice the pieces of its centre line, so a frame of strokes
  reaches the bound of ADR-0515 with half the contours.
- Bad, because each shape and width is a draw of its own: the heavy frame of `perf.rs` takes 187
  draws in place of 85.
- Bad, because a stroke whose shape or width changes in each frame, an arc that grows, is outlined and
  cut in each frame. It was tessellated in each frame before.
- Neutral, because a frame whose crowd of paths holds one hairline is drawn as tiles past the bound,
  which costs a slow GPU up to 3 ms in the scenes of ADR-0515.

### Confirmation

- `src/tests/stroke_tiles_readback.rs`: `a_stroke_holds_the_share_of_each_pixel_it_covers` compares
  strokes and the shapes of §1 with a supersampled oracle;
  `a_translucent_stroke_that_crosses_itself_covers_once`,
  `a_stroke_thinner_than_a_pixel_adds_up_to_its_width` and
  `a_hairline_is_a_pixel_wide_at_every_scale` hold §2, §3 and the last rule of §5;
  `the_dashes_of_a_shape_start_where_its_path_does`, `copies_of_a_stroke_are_one_draw` and
  `the_triangles_of_a_stroke_are_those_of_its_outline` hold §1, §4 and §5.
- `record::path_tiles::stroke::tests` hold the outline itself: random contours and shapes stroked
  wider than they are, each point within half the width of a round stroke covered and none beyond
  (`a_stroke_of_any_contour_covers_what_lies_within_half_its_width`), a contour that turns straight
  back, a wide curve with butt ends, dots, dashes, the miter limit,
  a stroke far from the origin, and what is refused. `a_stroke_wider_than_its_circle_has_no_hole` and
  `a_turned_thin_border_is_not_broken` read the first and the ring of §1 back.
- `a_band_whose_sides_meet_covers_its_area` (`tests/thin_shape_coverage.rs`) holds the rings of §1 to their area,
  and `the_borders_of_rectangles_are_one_draw` (`stroke_tiles_readback.rs`) borders to one draw.
- `path_heavy_frame` (`tests/perf.rs`) counts no four-sample pass, and
  `warm_path_tiles_frame_allocates_nothing` holds a warm frame of fills, strokes and dashes to no
  allocation while it is recorded.

## Pros and cons of the options

### 1. Triangles at four samples

- Good, because it is built, and a crossing is exact to a sample.
- Bad, because of the pass and the depth attachment, five levels at an edge, and the dropout of a
  thin stroke in the modes that cannot scale its alpha.

### 2. The outline as a fill

- Good, because joins, caps, miters and dashes are geometry, exact by construction, and nothing new
  runs on the GPU.
- Bad, because of the pieces and of the sum at a crossing within a pixel.

### 3. A distance shader

- Good, because a tile lists the centre line alone, half the pieces, and a width is a number in the
  instance, so an animated width cuts nothing.
- Bad, because the distance gives round joins and round caps only. A miter, a bevel, a butt cap and a
  dash's end need planes of their own beside each piece, and the coverage from a distance is a ramp
  that is wrong where the stroke is thinner than a pixel or turns inside one. It can be added under
  this rule for round strokes if their number asks for it.

### 4. Expansion on the GPU

- Good, because the CPU sends the centre line, and a scene of thousands of changing strokes is
  expanded in parallel (Levien and Uguray; `vello`).
- Bad, because WebGL2 and OpenGL ES have no compute shader, so option 2 would be needed beside it,
  and a stroke that does not change has nothing to gain from it.

## More information

Making an outline takes the CPU of a development machine 1 microsecond for a line, 15 to 40 for a
circle 24 to 200 units across and 110 for a wave of twelve curves, once for an entry. The GPU time of strokes as tiles is still owed, with the runs on other backends
([gaps](../gaps.md#a-path-as-tiles-what-is-left)).
