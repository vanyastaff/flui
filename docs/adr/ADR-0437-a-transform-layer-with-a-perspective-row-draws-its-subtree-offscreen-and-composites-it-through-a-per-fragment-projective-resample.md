# ADR-0437: A transform layer with a perspective row draws its subtree offscreen and composites it through a per-fragment projective resample

- **Status:** Accepted (2026-12-10)
- **Date:** 2026-12-10
- **Revised:** 2026-12-30 (§2: the input lies where the layer shows, as large as its box shows),
  2026-12-26 (§2: a pixel shows the mean of what it covers, the scale follows no clip), 2026-12-23 (§1: coordinate queries, hits,
  semantics, the contrast audit and what a matrix hides read the same flattened maps)
- **Superseded-by:** [ADR-0465](ADR-0465-a-canvas-op-recorded-under-a-perspective-row-is-refused-at-recording-and-perspective-is-drawn-by-a-transform-layer.md)
  for §3 only (a canvas refuses an op under a perspective row when it records it, so the engine
  no longer collapses one); §3 below states the current rule
- **Related:** [ADR-0436](ADR-0436-a-tilted-card-is-its-live-subtree-under-a-perspective-transform-and-a-scene-view-picks-meshes-by-raycast.md)
  (the `Transform3d` whose layer this draws), [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (the frame graph the group lowers onto), [ADR-0456](ADR-0456-off-frame-pipeline-warmup-folds-dual-source-blends-and-retains-precompiled-programs.md)
  (no pipeline is compiled on the frame path), [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (the grid a flattened transform keeps), [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  (text resolution under a projection)

## Context and problem statement

`flui-engine` records every draw under a 2D affine transform: `ValidatedAffine::try_new`
(`crates/flui-engine/src/record/clip_geometry.rs`) admits the transform in force at each
concatenation, and its 2D pipelines take a 2x3 affine per instance, so no shader divides by `w`.
A `TransformLayer` whose matrix turns about X or Y, with or without a camera, recorded
`GeometryError::UnsupportedTransform` and the whole frame's recording was refused: a
`Transform3d` (ADR-0436) drew on the headless and test hosts and nothing on a GPU.

Two cases hide in "a 4x4 matrix". A 2D subtree lies on its `z = 0` plane, so only the matrix's x,
y and translation columns and its x, y and `w` rows reach it. When the `w` row takes nothing from
x or y (a turn about X or Y without a camera, a scale in z), the plane maps affinely and the 2D
pipelines can draw it. When it does (a camera over a turn), the plane maps through a homography:
straight lines stay straight, but lengths shrink with depth, and a point at or behind the camera
plane has no image. How does the engine draw both, without refusing the frame, under the
recording, damage and pipeline rules it already has?

## Decision drivers

- **Every 2D pipeline's antialiasing is analytic in local space.** Rects, rounded rects,
  superellipses, circles, clip masks and glyphs compute coverage from local distances and an
  affine Jacobian; under a perspective row the Jacobian varies per fragment.
- **Text keeps its route.** ADR-0430 draws glyphs as hinted masks at rest and distance fields
  under motion, both in device space; a projected glyph has neither.
- **No non-finite geometry is published** (`AGENTS.md`, "Recurring defects"): a quad that crosses
  the camera plane is cut before any divide, in bounds and in shaders alike.
- **Offscreens lower onto the frame graph** (ADR-0429) and no pipeline is compiled on the frame
  path (ADR-0456).
- **Damage and allocation follow what is shown**: the composite's bounds are the projected
  corners' box, and no input texture outgrows the device's texture limit.
- **Cost scales with the number of projected layers**, which in a UI is small (a flipped card, a
  carousel's few visible tiles), not with the number of draws inside them.

## Considered options

1. Flatten an affine plane map; refuse a perspective row (the frame keeps failing for a camera).
2. Native perspective in every 2D pipeline: a 3x3 homogeneous transform per instance, `w` handed
   to the rasteriser, as Impeller and Skia Graphite draw a perspective matrix.
3. An offscreen of the subtree in the layer's own space, composited as a textured quad whose
   corners carry `w`, so the rasteriser interpolates its UVs perspective-correctly, as Chrome's
   compositor, WebKit and Core Animation composite a 3D-transformed layer.
4. An offscreen of the subtree drawn under the transform outside the layer, as an image-filter
   group of the frame graph, composited by a resample pass that maps each output pixel through
   the inverse homography and divides per fragment.

## Decision

Chosen option: 4 for a perspective row, with option 1's flattening for an affine plane, because it
draws a projected subtree exactly per fragment through machinery the frame already lowers, keeps
every 2D pipeline and the text route unchanged, and cuts at the camera plane on the CPU and in the
shader with one constant.

### §1 The plane map

`record::plane_map::PlaneMap::of(&Matrix4)` reads the matrix's map of the `z = 0` plane:

- `PlaneMap::Affine(Matrix4)` when the `w` row's x and y entries are zero and its constant is
  positive: the matrix with its z column and z row dropped, divided by that constant. A planar
  matrix passes unchanged, so every existing frame records the same bits. A matrix with a value
  that is not finite passes whole and validation refuses it as before.
- `PlaneMap::Projective(glam::DMat3)` otherwise: the plane's homography, whose third row is the
  camera depth `w`. A `w` constant at or below zero lands here and shows nothing.

`FramePainter::open_transform_layer` and `FramePainter::transform` (a command's matrix) take the
map; an affine one concatenates as before. A transform is flattened at each layer, as CSS's flat
`transform-style` flattens and as `Matrix4::project_plane_point` projects.
What answers of a box's place composes the same flattened maps (`Matrix4::flattened`), so it stands
where the box is drawn: coordinate queries (`PipelineOwner::transform_to`), the placement an inspector
outlines (`presented_placement`), the transform a hit records, a semantics node's rect, the contrast
audit's mask and the scene's damage. The product of the matrices is another place: two turns of 45° about
Y make one of 90°, which shows nothing, and the picture stands at half its width. Whether a matrix
hides its subtree, from the paint and from a hit alike, is the flattened map's determinant too: a scale
that leaves no depth hides nothing.

### §2 A transform layer with a perspective row

`open_transform_layer` saves, then opens
`save_layer_with_image_filter(ImageFilterSpec::Chain([ImageFilterPass::Projective(ProjectivePass
{ map, filter, input_limit })]))`, and the subtree draws under the transform outside the layer,
not under the layer's matrix. `close_transform_layer` restores the group, then the save; the
dispatcher keeps one `TransformScope` per open offset or transform push, so its argument-less
`pop_transform` closes what the push opened.

- **The map.** `filters::resample::Homography` holds the device homography `P · H · P⁻¹` (the
  parent's affine transform `P`, the plane map `H`) and its inverse. A homography whose
  determinant is not normal (a card seen exactly edge on) draws nothing: the transform collapses.
- **Supersampling.** The subtree draws under `S · P`, `S` a uniform scale (with a move, below) by the largest
  magnification the projection shows (`Homography::shown_part`, the greatest singular value of its Jacobian at
  the corners of what is judged), clamped to `1.0..=MAX_SUPERSAMPLE` (2.0). The pass's map is `F · S⁻¹`.
  Judged is what the viewport shows of the box the layer states (`TransformLayer::holding`), or of all of its
  plane where it states none: a plane comes near the camera past a small card, which was then drawn at twice its
  size with nothing to show for it. The paint states the box: a node's own, for its own transform, and that of
  the child for a transform a painter gives it, where that child is all it holds. What reaches past the box is
  drawn at its scale, less sharp past a near edge than it would be alone; a box that is empty or out of sight is
  as none. The box is part of the layer, so a change of it damages all the layer shows, and a partial frame
  draws the layer at the scale of the pixels beside it. A scale judged over the drawn content would break that,
  since a change of the content damages its own pixels alone, and one judged under the clips would too.
- **Steps.** The scale goes from 1 to 2 by sixteenths, the next one up, less 1/64 which the filter reads between
  texels. A card in a turn asks for another magnification each frame, and glyphs, blurred shadows and path
  masks are kept by their size.
- **Where the input lies.** `S` also moves the subtree, from the corner of the layer's box as its parent draws
  it, or from the layer's origin where it states no box, to where the camera shows that, on a window magnified
  by the scale and by a step at the least, and by an even number of pixels, which keeps the quads a shader takes
  its derivatives over. The inputs of cards that lie apart on the screen lie apart too, though their matrices
  alone put them there, and share a texture (ADR-0429 §4). The noise of a gradient, which is that of the pixel
  (ADR-0525 §4), stays with the pixels of the input and not with the card. A corner or an origin behind the camera or far off the
  viewport moves nothing.
- **The pass.** `filters::resample::draw` takes a `ResamplePlan`, whose map is a homogeneous `glam::DMat3`: each output texel
  shows the input at `(X, Y) / Z`, `(X, Y, Z) = map · (p, 1)`. `Z`
  is the reciprocal of the shown point's camera depth, so the shader reads transparent black where
  `Z <= 0` or `Z · W_MIN > 1`. `ResampleUniforms` gains `projective: vec4<f32>` (the map's third
  row and `W_MIN`) and grows from 64 to 80 bytes; an affine map passes `[0, 0, 1, W_MIN]`, whose
  divide by one changes no bit of a transform image filter or a backdrop resample.
- **A pixel shows the mean of what it covers** (`ResampleFilter::Mean`). The singular values of the
  map's Jacobian at the pixel's centre say how many texels of the input the pixel covers along the
  direction in which the map shrinks the most, and across it. The pixel takes a grid of bilinear
  samples a pixel wide each way and turned to those directions, about one sample a texel and at most
  16 each way, and shows their mean; each sample is mapped and tested against the camera plane and
  the content's edge on its own. A pixel that covers one texel or less takes the one sample at its
  centre, and a supersampled input is averaged down by the same grid. A grid laid along the screen's
  own axes would take the product of both for a plane that recedes along the screen's diagonal, many
  times the texels it covers. The turned grid's corners stand out of the pixel by less than a quarter
  of one (`ResampleFilter::spill`), by which the output support and the demand grow, so a sample
  finds its input in a partial frame too. A pixel the horizon or the camera plane crosses with its centre
  beyond it takes a grid of 4 by 4, so the part of it that does show content is not lost. The pass is
  charged the samples its pixels take, counted at the centres of 8 by 8 parts of its output
  (`ProjectivePass::samples`): the area of the input does not say them where the map shrinks one way
  and enlarges the other. Weighed against it: a mip chain of the offscreen takes a texture a third larger and
  a pass a level for every projected layer in every frame, and shrinks both ways alike, so a plane
  that recedes one way blurs the other; a sampler's anisotropic read lifts that blur up to a ratio of
  16, needs the same chain, and WebGL2 has it as an extension only.
- **Bounds.** `Homography::output_bounds` carries the input support's corners through the map and
  cuts the quad at `w >= W_MIN` (`1 / 1024`) before the divide (Sutherland-Hodgman in homogeneous
  coordinates): the group's output support, and so its composite and damage, is the projected
  corners' box. `Homography::input_bounds` cuts the output's preimage to `W_MIN <= w <= W_MAX`
  (256) and the pass intersects it with `input_limit`, a square of the device's texture limit
  that holds what shows of the layer's box in the input, or the near part of it where that is longer, or lies about the
  origin of a layer without one, so the preimage of an output that holds the plane's horizon asks for
  no texture past the limit.
- **The frame graph.** The group is a `DrawItem::Filter` whose pass the lowering declares as a
  `PassKind::Filter` step into the projected frame, as it declares a `Resample`; the parent's
  clips apply at the composite, as for every image filter.
- **Pipelines.** The pass draws with `PipelineSet::resample`, which the context builds with the
  core set before the first frame; no pipeline is added.

### §3 A command's matrix with a perspective row

A canvas command's matrix is installed per command, outside the layer walk's push and pop, so no
scope closes a group around it. A canvas refuses an op recorded under such a matrix by its kind
and counts it (ADR-0465 §2), so no command carries one; a matrix that does reach
`FramePainter::transform` is a recording defect, which a debug build stops on and a release build
collapses (ADR-0465 §3). A painter that draws under a camera wraps its subtree in a `Transform3d`
layer, which §2 draws.

### Consequences

- Good, because a `Transform3d` with a camera or a turn about X or Y draws on every GPU host, and
  a frame no longer fails for any finite transform.
- Good, because the perspective is exact: the inverse homography is evaluated at each sample of a
  pixel, not interpolated from vertices, and the camera plane is one comparison.
- Good, because the subtree's content draws through the 2D pipelines as it does flat: its
  analytic antialiasing, its text route and its clip chains are unchanged, and the projection
  resamples a finished picture, as a compositor does.
- Good, because no pipeline, bind-group layout or frame-graph stage kind is added: the pass is a
  second map shape of the resample the transform image filter lowers to.
- Bad, because each projected layer costs an offscreen and a full-screen-quad pass over its
  projected box: a carousel of many tilted tiles pays per tile, where native perspective would
  pay nothing extra.
- Bad, because magnification past `MAX_SUPERSAMPLE` softens, content whose input shrinks more than
  sixteen times one way (eight, where it is supersampled twice) is sampled further than a texel
  apart, and text on a tilted card is a resampled mask or field, not a projected glyph.
- Bad, because nested transforms with depth terms flatten at each layer, as CSS's flat style does;
  a subtree that relies on two such layers composing as one 4x4 matrix (`preserve-3d`) draws
  flattened. Widgets that share one space are the planes of a `Space3d`, one layer each (ADR-0591).
- Neutral, because content of the plane more than `W_MAX` deep or farther than half the texture
  limit from there, in input pixels, is not read: it would cover less than one output
  pixel per 256 of its own, or lie past what one texture holds.

### Confirmation

- `flui-engine`: `tests::projective_layer_readback::a_card_turned_under_a_camera_draws_its_near_edge_taller`
  (a 200 x 100 card turned 55 degrees about Y under a camera 800 px away records; its near and far
  edge columns are each the height `Matrix4::project_plane_point` gives within 2 px, the near one
  taller by more than 15 px; inside the flat card but outside the turned one nothing is drawn, and
  above the flat card at the near edge the card is drawn).
- `tests::projective_layer_readback::a_card_turned_about_x_without_a_camera_draws_at_its_cosine`
  (60 degrees about X with no camera draws the card at 50 of its 100 px).
- `painter::tests::filter_sheets::turned_cards_share_their_textures_and_passes` and
  `mapped_pictures_in_one_sheet_look_as_in_their_own` (the inputs of cards that lie apart share textures, and look as they
  do in textures of their own).
- `tests::projective_layer_readback::a_card_crossing_the_camera_plane_draws_its_front_part` (a
  card whose near part lies behind the camera records, draws up to its far edge and not past it,
  and a picture beside it draws).
- `tests::projective_layer_readback::a_receding_plane_of_thin_lines_fades_to_an_even_grey` (lines a
  pixel wide on a plane turned 75 degrees that recedes up the screen, across it and along its
  diagonal: every place that covers 2 to 7 of them is grey within what a mean over so many allows)
  and `tests::projective_layer_readback::a_far_plane_fades_evenly_across_its_lean` (the other way of
  the grid, in every channel, with translucent lines).
- `tests::projective_layer_readback::a_pixel_the_horizon_crosses_shows_what_its_samples_reach` (a pixel
  the horizon crosses, and one whose centre lies nearer than the camera plane) and
  `record::command_ir::filter::tests::a_projective_pass_is_charged_the_samples_it_takes`.
- `tests::projective_layer_readback::a_canvas_transform_with_a_perspective_row_drops_only_its_draws`
  (§3, through the recording refusal).
- `painter::tests::projective::a_projective_layer_records_a_supersampled_group_bounded_by_its_projected_corners`
  (one `DrawItem::Filter` with one `ImageFilterPass::Projective`; its output support is the
  projected corners' box grown by at most 6 px; its input frame exceeds the card's 200 x 100
  device pixels; the frame graph gives it a stage) and
  `painter::tests::projective::a_layer_seen_edge_on_records_nothing_and_fails_nothing`,
  `painter::tests::projective::a_projective_layers_scale_does_not_follow_its_clip` and
  `painter::tests::projective::a_projective_layer_is_drawn_as_large_as_its_box_shows`. That another box damages the
  whole card is `another_box_of_a_card_damages_all_of_it` in `flui-layer`, and that the paint states the boxes
  `space_3d_states_the_box_of_each_plane` in `flui-objects`.
- §1's reading by everything but the engine: `a_box_under_two_turns_is_answered_where_it_is_drawn` and
  `a_hit_under_two_turns_reads_the_point_drawn_there` (`crates/flui-rendering/tests/nested_turns.rs`),
  `a_text_under_two_turns_is_judged_on_the_fill_it_is_drawn_on` (`tests/text_contrast.rs`), and in
  `flui-objects` `a_transform_of_no_depth_shows_and_hits_its_child`.
- `filters::resample::homography` tests (bounds cut at the camera plane, nothing for a rect wholly
  behind it, the largest scale where the card nears the camera, a folded plane is no homography)
  and `record::plane_map` tests (a planar matrix passes unchanged, a turn about X flattens to its
  cosine, a camera over a turn is projective, a camera over an unturned plane is affine).
- The layout assertions in `crates/flui-engine/src/filters/resample/pipeline.rs` pin
  `ResampleUniforms` at 80 bytes with `projective` at offset 64.

## Pros and cons of the options

### 1. Flatten an affine plane map; refuse a perspective row

- Good, because it is a few lines and draws a turn without a camera.
- Bad, because the case `Transform3d` exists for, a camera over a turn, still fails the whole
  frame, which is the defect.

### 2. Native perspective in every 2D pipeline

- Good, because a projected layer costs no offscreen and no extra pass, and geometry stays sharp
  at any magnification: Impeller's vertex stages multiply a 4x4 `mvp` into clip space and let the
  rasteriser divide (`flutter/engine` `impeller/entity/shaders/`), and Skia's `SkM44` canvas
  matrix reaches Graphite's renderers whole.
- Bad, because every pipeline's analytic coverage assumes an affine local-to-device map: each SDF
  shape, clip mask, gradient, path cover and glyph would need a per-fragment Jacobian, and the
  distance-field and mask glyph routes of ADR-0430 have no projected form. The rewrite touches
  every instanced pipeline, its instance layout and its readback suite.
- Bad, because the camera-plane cut moves into every draw's tessellation or relies on the
  rasteriser's clip at `w = 0`, which bounds and damage computed on the CPU must then repeat for
  each draw.

### 3. An offscreen in the layer's own space and a quad with `w` at its corners

- Good, because it is what Chrome's compositor does with a layer under a 3D transform (its tiles
  are drawn as quads under the layer's 4x4 transform, `chromium/src` `components/viz/`), what
  WebKit's texture mapper and Core Animation's render server do with a `CATransform3D` whose `m34`
  holds a perspective, and the rasteriser's perspective-correct interpolation does the divide.
- Good, because the offscreen's resolution is free of the parent's transform.
- Bad, because it needs a new draw item, a new pipeline with the frame's clip binding and blend
  modes, and a lowering of its own onto the frame graph, beside the image-filter group that
  already offscreens a subtree and composites it through a map.
- Bad, because the layer-space offscreen needs the subtree's bounds in that space before it is
  recorded, which the scene walk does not carry, and the camera-plane cut must still be done on
  the CPU for the quad (CSS Transforms 2 asks for the cut at `w > 0`).

### 4. An image-filter group of the frame graph and a per-fragment projective resample

- Good, because the frame already offscreens an image filter's subtree, sizes its input from the
  output's preimage and the content's support, lowers it onto the frame graph and applies the
  parent's clips at the composite: only the map changes shape.
- Good, because the per-fragment inverse map is exact, its camera-plane test is one comparison
  against the constant the CPU bounds cut at, and an affine map through the same shader changes no
  bit.
- Bad, because the input is drawn in the parent's device space, so its resolution follows the
  parent's transform; the supersampling of §2 restores it up to `MAX_SUPERSAMPLE`.
- Bad, because the cost per projected layer is an offscreen and a pass, as for option 3.

## More information

- CSS Transforms Module Level 2, "Processing of Perspective-Transformed Boxes" (the cut at
  `w > 0` before the divide) and `transform-style` (flattening):
  <https://www.w3.org/TR/css-transforms-2/>.
- Core Animation's `CATransform3D` and `m34`:
  <https://developer.apple.com/documentation/quartzcore/catransform3d>.
- Skia's `SkM44`: <https://api.skia.org/classSkM44.html>.
- Revisit when a frame holds many projected layers (a scrolling carousel of tilted tiles) and the
  per-layer offscreen shows in the frame budget, or when text on a steeply tilted card must stay
  crisp past twice its size: option 2, starting with the rect, rounded-rect and glyph pipelines,
  is then the stronger shape, and the pass of §2 remains for content that has no projected form.
