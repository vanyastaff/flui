# ADR-0425: Content snaps to the device grid in its rest frame, and a transform states whether it is moving

- **Status:** Accepted (2026-12-09)
- **Superseded-by:** [ADR-0454](ADR-0454-a-2d-pass-that-draws-a-tessellated-edge-draws-at-four-samples-and-resolves-into-its-targets-image.md) for the supersampled tile it names as a target of another density and as a rectangle fill's route: the tile is deleted, and a non-`SrcOver` rectangle fill tessellates into its target's pass, at that pass's sample count (ADR-0454 §3);
  [ADR-0517](ADR-0517-a-stored-bound-holds-under-any-upright-scale-above-its-node-and-a-blurs-reach-is-kept-beside-it.md)
  for §8's stored bounds only: a node keeps one bound, right under any upright scale;
  [ADR-0539](ADR-0539-a-clip-hides-what-lies-more-than-a-unit-past-it-whatever-map-stands-above.md)
  for §8's paint, with the target, the rows and the Confirmation line that name it: a clip's edge is one
  unit of the content, and no boundary keeps a factor
- **Date:** 2026-12-08
- **Revised:** 2026-12-28: §3, a chunk's fraction stands on a lattice; §6, an offset at an end stays there, and a range
  that moves the place an attempt was laid out at asks for one more;
  2026-12-30: §2, the motion of a viewer is told by its controller; §6, a viewport holds its scroll in one layer
  (ADR-0622) and lays out at the offset that layer holds;
  2027-01-01: Targets and Confirmation name `crates/flui-animation/tests/contracts/run_ownership.rs` directly
- **Supersedes:** [ADR-0098](ADR-0098-owned-f64-geometry-values.md) §6 for the tie of a
  content edge, where to snap, the animated layer, text, what layout snaps and the inner edge of a
  border, and §5 for `snap_device_edges` only; [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §4 for the kernel and the stored bound under a scale below 1, and §9 for the bits of
  `RasterKey` only; [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) §3 for
  the edge at a content's root and its Consequences bullet on a scale below 1 only. Each clause is
  quoted under "What changes in accepted records".
- **Related:** [ADR-0098](ADR-0098-owned-f64-geometry-values.md) (§6 decides the rounding rule,
  edges and covering bounds, where to snap and the width rule; this record gives them a Rust
  shape and changes the clauses "What changes in accepted records" quotes);
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (§4's
  kernel and stored bound and §9's recording key, each changed in one clause);
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) (§3's edge at a
  content's root, changed by §8);
  [ADR-0193](ADR-0193-directional-phase-names.md) (`is_animating()` is run ownership; §2 makes
  its change a notification);
  [ADR-0177](ADR-0177-controller-ordered-delivery.md) and
  [ADR-0178](ADR-0178-notification-first-failure-custody.md) (a disposed owner is silent; §2
  keeps that);
  [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  (§2: the engine narrows once, after composing);
  [ADR-0415](ADR-0415-motion-rests-within-half-a-device-pixel.md) (§3: the presentation's one
  store of its ratio)
- **Sources:** read on 2026-12-08 and cited inline. The commit of each could not be read when
  this record was written, so each is pinned by what its page shows:
  `servo/webrender`, crate `webrender` 0.70.1 as rendered at `doc.servo.org/src/webrender/`
  (`spatial_tree.rs`, `spatial_node.rs`; the page names no commit); `chromium/src`
  `cc/trees/property_tree.cc`, blob `a308c6a01c2ed0a80ae962f6ec13025d6b158166`; `flutter/engine`
  (the `flutter.googlesource.com/mirrors/engine` mirror) `flow/raster_cache_util.h`, blob
  `4489822cff3d0c534ddced94c28ceaf9e2cd2d98`. A blob id names the file's content; the two
  Gitiles pages show no line numbers, so those citations name the function.
- **Revised:** 2026-12-23: §3 and §7 have a scope's stored kernel follow from the version, as ADR-0304
  §4 now has it, so it loses the pixel a motion added when the motion ends; it grew by the maximum and
  shrank only when the scope was published again. §4 names `DrawOp::BoxShadow`: a row for the outer
  shadow without a blur, and the circle whose sharp shadow, border of sides that differ and image stand where it
  does. §8 reads the bound for a shrunk chain under a turning one too, as ADR-0304 §4 now keeps the
  pixels beside a corner; it named the scale alone. §4's clip rows say what cuts a rectangle off the
  grid since ADR-0489 has a scissor and a slot hold it, and a backdrop filter's bounds have a row of
  their own: they were covered with a layer's
- **Revised:** 2026-12-28: §4 is built for a paragraph's top, an inset shadow, a dashed or bevelled
  stroke of a rectangle and a layer's bounds, which have rows or clauses of their own. §3 says what
  holds the row a paragraph moves by: the margin of its ink box, not a kernel, which a clip would
  spend on its whole rectangle.
- **Revised:** 2026-12-28: §2's table has a row for a child a sliver places under a transform
  ([ADR-0544](ADR-0544-a-lazy-slivers-layout-places-a-child-under-a-transform-and-a-list-wheel-is-one-such-sliver.md) §1),
  and the layout context of a sliver has the ratio §5 names.

## Context and problem statement

ADR-0098 §6 is accepted and not built. Paths and lines are at `8803f09`.

| Fact | Evidence |
|---|---|
| A rectangle or rounded-rectangle fill snaps only when its paint turns antialiasing off; an antialiased one is drawn at its fractional device position | `crates/flui-engine/src/record/batches/shapes.rs:137-171`, `:488-509` |
| A hard rectangle clip snaps its scissor; an antialiased or rounded clip is evaluated at its fractional edges, and every rectangle clip also enters the clip chain unsnapped | `crates/flui-engine/src/record/state_stack.rs:590-604`, `:158-175`; `crates/flui-engine/src/painter/transform_clip.rs:140-163` |
| A fill's corners are composed in `f64`, a clip's in `f32` | `state_stack.rs:373-376`, `:530-576` |
| Whether an edge snaps is asked of the matrix, at three sites | `is_translate_scale`, `state_stack.rs:485`; read at `shapes.rs:137`, `:455` and `state_stack.rs:592` |
| A command's transform is installed and taken back by overwriting the matrix, outside the save stack | `crates/flui-engine/src/layers/dispatcher.rs:152-208`; `state_stack.rs:334-336` |
| An undashed solid line is an oriented quad with a width rule of its own, not a tessellation | `crates/flui-engine/src/record/batches/paths.rs:46-51`, `:555`, `:693` |
| A paragraph's row is `round(baseline × scale)` plus the floor of its top; its columns are quarter-pixel bins; `placed_glyphs` is public and a host calls it | `crates/flui-painting/src/display_list/paragraph.rs:359-394`; `crates/flui-native/src/window/linux/wayland/client_frame.rs:1586` |
| Two fills that meet at 7.75 device pixels leave `[221, 0, 34]` in the shared row, `[215, 0, 40]` under hard clips and `[165, 0, 90]` under antialiased ones, where `[255, 0, 0]` is asked | `adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset`, `tests/sliver_clip_readback.rs:212`, ignored at `:238`; `docs/gaps.md`, "Adjacent slivers at a fractional scroll offset leave a seam" |
| Nothing below `flui-objects` says a transform is moving: a transform layer is a matrix, and so is the link the scene maps a footprint through | `crates/flui-layer/src/layer/transform.rs:46-58`; `crates/flui-layer/src/scene/geometry.rs:39`, `:689`; `crates/flui-rendering/src/traits/paint_effects.rs:104`; `crates/flui-rendering/src/context/paint.rs:109` |
| The slide, scale and rotation transitions and the anchored drag share one render object, which reports its matrix as a layer a tick patches in place, a pure translation included, and holds the animation that drives it | `crates/flui-objects/src/proxy/animated_transform.rs:13-27`, `:77-108`, `:569-577`; `crates/flui-widgets/src/transitions/transform_view.rs:31-41`; `crates/flui-widgets/src/scroll/anchored_drag.rs:1249` |
| `RenderTransform` splices a pure translation as a child offset and reports no layer for it. Three of its functions decide that fork, `RenderContainer` decides it in three more over the same predicate, and `RenderFittedBox` in its paint | `crates/flui-objects/src/layout/transform.rs:186`, `:441-443`, `:465-470`, `:541`; `layout/container.rs:287-289`, `:435-439`, `:706-712`; `layout/fitted_box.rs:543` |
| An animation answers whether a run or a gesture holds it, and that answer can change with no notification: a stopped controller notifies its status alone, and the anchored drag only its position's activity listeners | `Animation::is_animating`, `crates/flui-animation/src/animation.rs:94-100`; `crates/flui-animation/src/controller/commands.rs:243-261`; `anchored_drag.rs:934-964`; `crates/flui-rendering/src/view/scroll_position.rs:429-439`, `:935-948` |
| Disposal ends the answer too, is silent by decision, and is reached from destructors, one of which delivers while the thread unwinds | ADR-0177 ("A removed listener or disposed owner is silent"); `crates/flui-animation/src/controller.rs:985-1003`, `:1391-1393`; `switch.rs:446-474`, `:498-505`; `animated_value.rs:855-875`; `driven.rs:193-197`; `vsync/retirement.rs:146-158` |
| A status is a direction, not a run: a write by `set_value` ends the run and can leave a directional status, and equal adjacent statuses are silent | `controller.rs:974`, `:1220-1229`, `:1313-1331` |
| A gesture that moves a panel by writing its controller therefore holds no run while the finger is down | `crates/flui-material/src/drawer.rs:679`; `crates/flui-widgets/src/navigator/back_gesture.rs:125` |
| Every combinator relays its parent's value notifications, and what rebuilds per tick listens to one `Listenable`; a view with two sources relays them into a notifier of its own | `link_parent`, `animation.rs:277-291`; `crates/flui-animation/src/proxy.rs:133-176`; `crates/flui-widgets/src/transitions/animated_builder.rs:30-46`; `crates/flui-widgets/src/navigator/modal_route.rs:253-260`; `crates/flui-widgets/src/animated/animated_container.rs:154-186` |
| The viewer rebuilds on its controller's listenable alone; a release at zero speed and the end of a fling write no matrix | `crates/flui-widgets/src/scroll/interactive_viewer/state.rs:199-201`, `:309`; `interactive_viewer/fling.rs:102-114`, `:321-327`, `:337-344`, `:390-393` |
| Scrolling is layout: a viewport lays its slivers out from `ViewportLayout::pixels()` | `crates/flui-objects/src/sliver/viewport/viewport.rs:525`, `:547`; `crates/flui-rendering/src/view/viewport_offset.rs:122-124` |
| A chunk's recording is keyed by the fraction of its device translation, whose bits change when a fraction that is not dyadic crosses a power of two | `crates/flui-engine/src/record/cache/key.rs:44-60`; ADR-0304 §9 |
| `snap_device` is the extent rule of every host; `resolve_stroke_width` has no caller, and layout has no access to the ratio | `crates/flui-foundation/src/geometry/snap.rs:205-228`, `:237`; `rg -n device_pixel_ratio crates/flui-rendering/src/context` finds only `paint.rs` |
| No layout reads a border's width: `Container` does not fold it into its padding, and a border is painted as a ring or as four rectangles from the authored widths | `crates/flui-widgets/src/container.rs:61-66`; `crates/flui-painting/src/styling/box_decoration_paint.rs:736-795` |
| A node's stored bound and a boundary's paint take a scale above them as 1 or more | `Scope::out_of` measured a stored bound by the content's own maps, before ADR-0517; `crates/flui-rendering/src/pipeline/owner/paint/reach.rs:25-47` |

Content that moves by a fraction of a pixel each frame and is snapped edge by edge changes size
by a device pixel from frame to frame. Content that is never snapped is blurred and leaves the
seam measured above. Which content snaps, in which space, through which one function, and how
does the engine learn that a transform is moving and that it has stopped?

## Decision drivers

- A settled edge parallel to an axis lies on a pixel boundary: no blur, and two things placed
  at one coordinate (two fills, a fill and a clip, a border's inner edge and the child inset by
  it) share it after snapping.
- A box keeps its device size while it moves.
- A source that does not say it moves degrades to sharp content, and a live source that said so
  cannot leave it said after its run: no content stays unsnapped at rest.
- One rule for the pixels a frame draws and the damage it reports (ADR-0304 §4).
- The frame path is synchronous: no history kept per node, no frame scheduled only to notice that
  motion stopped, no allocation and no pass added per draw command.
- Rules are types: a pipeline cannot draw a rectangle that skipped the snapping function, a
  transform cannot be built or handed across a crate without stating its motion, and the grid
  cannot be changed apart from the matrix it belongs to.
- An application author who uses the framework's transitions writes nothing.
- Each step lands as one change, and a case a step leaves drawn worse than `main` until a
  later one is named with the change that ends it.
- Motion advances evenly at any speed. The chosen option gives this up for a slow translation
  at a low ratio; "Consequences" says what that costs and what restores it.

## Considered options

For which content snaps, and where:

1. The driver of a transform states its motion on the layer; content snaps in the rest frame;
   a moving translation is carried in whole device pixels.
2. As 1, with a moving scope drawn at its fractional offset, antialiased (ADR-0098 §6's clause
   applied to an engine that draws a layer's content directly).
3. As 1, with each moving scope rastered into a texture of its own and composited at its
   fractional offset.
4. The rendering pipeline infers motion: a node whose composed paint transform changed within
   the last N frames paints unsnapped, keyed by `RenderId`.
5. The engine infers motion from retained identity: a scene node or effect whose transform
   differs from the last version's is drawn unsnapped.
6. No statement: the translation of every transform scope is rounded once and edges snap inside
   the scope.

For how a statement follows the run it was read from:

7. A change of `Animation::is_animating()` is a notification of the animation's `Listenable`,
   like a change of its value.
8. `Animation` gains a channel of its own for run ownership, which every implementor forwards.
9. A transform is `Moving` for as long as its source is attached, whatever the source is doing
   (Chromium's potentially-animated flag).

## Decision

Chosen options: 1 and 7. Option 1 is the only one in which a settled frame, a moving frame and
the frame between them are each sharp, keep every box's size and share edges, with no history,
no texture and no pass. Option 7 delivers the end of a run to everything that already listens
to the animation, the render object and every view that rebuilds per tick alike, through the
relays the combinators already hold.

### Targets

Each row is held by a test or an assertion, built by the change the last column names ("What
each change builds"). *new* marks a test that does not exist at `8803f09`. The harnesses:

- **batcher**, *new*: a test module beside the batcher
  (`crates/flui-engine/src/record/batches/`) that drives `GpuStateStack` and
  `DrawBatcher::draw_*` on a `DrawSegment` with no device, as the test at
  `record/batches.rs:622` does, and reads `DrawSegment::rect_batch`
  (`record/command_ir.rs:273`), `GpuStateStack::current_scissor` (`state_stack.rs:434`) and
  `ClipChain::rects`, an accessor under `#[cfg(test)]` that it adds. It reaches every carrier
  that takes no texture and no atlas. A scene cannot come this way: `LayerDispatcher::new`
  takes a `FramePainter` (`layers/dispatcher.rs:79`), which takes a device.
- **engine readback**: `crates/flui-engine/src/tests/` with `HeadlessRenderer`, in a module
  named `*_readback`, which CI's GPU job runs on lavapipe with the crate's library tests
  (`.github/workflows/ci.yml:859`) and `.config/nextest.toml:216` groups by that suffix. It
  holds the rows that need a layer, a command's transform, a texture or the atlas.
- **facade readback**: `tests/` with `SceneHost` and `HeadlessRenderer`
  (`tests/sliver_clip_readback.rs:20-31`). New rows join the table
  `sliver_clip_readback::sliver_clip_readbacks` or the module
  `composited_layer_update_readback`, which the filters name already (`ci.yml:862`, `:873`;
  `nightly-platforms.yml:227`; `nextest.toml:216`).
- **harness row**: `crates/flui-objects/tests/render_object_harness.rs` on
  `flui_rendering::testing::RenderTester`, read through `RenderReads` and `FrameRun::draw_list()`.
- **scene**: `crates/flui-layer/tests/scene_damage.rs`.
- **contract**: a module of `crates/flui-animation/tests/contracts/`.
- **scenario**: `flui_testing::scenario::Tester` in `crates/flui-widgets/tests/`.
- **heap**: `flui_foundation::testing::heap::CountingAllocator` as the target's
  `#[global_allocator]`, in `crates/flui-engine/tests/warm_frame_allocations.rs`, which needs
  an adapter.

| Target | Bar | Held by | Change |
|---|---|---|---|
| A run's end reaches every reader | for each source and each operation that starts or ends a run on a live source, the answer a value listener read at its last notification equals `is_animating()` after the call; a disposal calls no listener | `crates/flui-animation/tests/contracts/run_ownership.rs`, contract, *new*; `a_released_drag_tells_its_listeners_it_rests`, unit test of the drag's private `DragOffset` directly and through a `ProxyAnimation`, *new*, and the drag's release through the widget with the statement change, scenario | animation |
| A statement rebuilt per tick ends with its run | the lift, the shared-axis page, `AnimatedContainer` and the viewer (a release at zero speed and the end of a fling) each report an `at_rest` transform in the frame after the run or gesture ends | `a_rebuilt_transform_comes_to_rest_with_its_run`, scenario, *new* | statement |
| The statement moves no pixel by itself | a moving translation carried as a layer reads as the same translation spliced as an offset | `the_transform_update_path_and_a_repaint_produce_the_same_pixels` (`tests/composited_layer_update_readback.rs:222`), with a translation row | statement |
| Two fills or clips that share an edge off the grid | the shared row reads `[255, 0, 0]` within 2 on lavapipe in every row of the table (boxes, decorated slivers, hard clips, antialiased clips, rectangles and rounded rectangles) | `adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset`, facade readback; its row moves into `sliver_clip_readbacks` and the table `sliver_clip_seam_readbacks` goes | grid |
| Every row of §4's table | each device edge is whole at three fractional origins, at an origin 1/1024 below a half, at 40 000.25 device pixels, and at ratios 1, 1.25, 1.5 and 2; a scissor and the clip link beside it hold one rectangle; under a rotation a hard clip's scissor covers its bounding box | `every_axis_aligned_pipeline_lands_on_pixel_edges`, batcher, *new*; the image, tile, nine-slice and texture rows in `every_image_pipeline_lands_on_pixel_edges`, engine readback, *new* | grid |
| One edge reached by two expressions | `scale × (a + b)` and `scale × a + scale × b` on either side of a half land on one boundary | `two_expressions_of_one_edge_fit_alike`, a unit test beside `fit` in `flui-engine`, *new* | grid |
| A paragraph and a box at one coordinate | the top the engine hands `placed_glyphs` and the box's fitted top edge are one device row at the same origins and ratios, an origin within the reach below a half among them | `a_paragraph_top_and_a_rect_edge_share_a_row`, a unit test beside the function that splits a `Ctm` (§3), *new* | grid |
| A ring and a box inset by the ring's width | the ring's inner edge and the box's edge are one boundary on every side at ratios 1.25, 1.5 and 1.75 and three fractional origins, and every side of a ring with a width covers at least one device pixel | `a_ring_and_an_inset_box_share_their_edge`, batcher, *new* | grid |
| A fill thinner than a device pixel under a scale of 0.5 | it keeps its coverage at four phases; it neither vanishes nor grows to a pixel | `a_rectangle_thinner_than_a_pixel_covers_its_area` (its `Halved` placement), engine readback in `tests/thin_shape_coverage.rs` | grid |
| Boxes under a moving translation at ratios 1, 1.25 and 1.5 | every rectangle instance has the same device width and height at 16 offsets a third of a pixel apart | `a_moving_translation_keeps_every_device_size`, batcher, *new*; `a_slide_keeps_every_device_size_between_frames`, facade readback in `composited_layer_update_readback` over `RenderAnimatedTransform` and a controller ticked by hand, *new* | grid |
| The same offsets, once the chunks are admitted | `chunks_recorded` is 0 in every later frame, across 4096 device pixels of travel | `a_moving_translation_replays_its_recordings`, engine readback, *new* | grid |
| A frame that repaints one boundary under a moving translation | its pixels equal a full frame's | `a_damaged_frame_under_a_moving_scope_matches_a_full_one`, engine readback with `mismatches` (`damage_readback.rs:842`), *new* | grid |
| The flip of a statement | a patch that changes only the motion is one damage, of the scope's footprint with its kernel | `a_motion_flip_damages_the_scope_once`, scene, *new* | grid |
| The cost of the statement | a frame under a moving scope allocates what the same frame allocates at rest, and its `RasterCounters::render_passes` (`crates/flui-foundation/src/raster_counters.rs:18`) equal the frame's at rest; `size_of::<TransformLayer>() <= 64` and `size_of::<Ctm>() <= size_of::<glam::DMat4>() + 56`, asserted in `const` | `a_frame_under_a_moving_scope_allocates_what_it_does_at_rest`, heap, *new*; `a_moving_scope_adds_no_pass`, engine readback, *new*; the two `const` assertions; `a_steady_state_frame_allocates_nothing` (`crates/flui-animation/tests/tick_allocation.rs`) and the `slide_transition_tick` perf scenario (`crates/flui-widgets/tests/perf.rs`) keep their counts | statement (the layer's size, the two kept counts), grid |
| Recording cost per command | the first-frame and update rows of the `raster_share` bench (`crates/flui-app`) within 2% of `main` | a run by hand on a machine with an adapter and a display server, on the branch and on `main`, dated in the change; no job holds it | grid |
| A list scrolled at a fractional speed at a ratio of 1.25 | its content moves by whole device pixels, so each row keeps its device height, the last row meets the viewport's end, and once the rows are admitted a frame records only the ones it brings in | `harness_viewport_lays_out_at_a_whole_device_pixel_of_its_offset`, harness row over the three viewports; `a_fling_at_a_fractional_ratio_replays_its_rows`, engine readback | scroll |
| A border of one logical pixel | each side covers one device row or column at ratios 1.25 and 1.5, at three fractional origins, and a child inset by `ResolvedBorder::insets` meets it | `a_one_logical_pixel_border_is_one_device_pixel`, batcher over `paint_border`, *new* | widths |
| A clip's shared pixel under an ancestor scale of 0.5 | the cull keeps the node, a placement damages the pixel, and a boundary's paint keeps the child | `an_ancestor_scale_below_1_keeps_the_pixel_a_content_clip_shares`, scene, and `harness_a_boundary_under_a_scaled_ancestor_keeps_the_child_its_clip_edge_shares`, harness row, *new* | §8 |

### §1 The rounding rule, and a reach at the tie for content

ADR-0098 §6's rule stands: nearest boundary, ties toward +∞, edges and not sizes, covering
bounds outward. `snap`, `snap_device`, `device_extent` and `device_size` keep the exact tie: an
extent is one number a host reads from its system, no second expression reaches it, and
`a_surface_side_is_snapped_to_whole_device_pixels`
(`crates/flui-foundation/tests/geometry/window_metrics.rs:132`) holds it unchanged.

A content edge is reached by two expressions, and for it a coordinate within `TIE_REACH` below
a half counts as the half:

```rust
// flui-engine, crate-private, in the module of `Ctm` (§3): the only code that reads the reach
/// How far below a half a content edge still rounds up: 1/512 of a device pixel.
const TIE_REACH: f64 = 1.0 / 512.0;
/// A device coordinate on its boundary: the nearest; from `TIE_REACH` below a half upward, the next one.
fn fit(x: f64) -> f64;   // x - floor(x) >= 0.5 - TIE_REACH
```

Two fills share an edge only if both snap the same number, and the two are computed along
different chains: one as `scale × extent + translation`, the other as the translation of the
next chunk. In `f64` the two can differ in their last bit. At a ratio of 1.5 every odd logical
coordinate is a half in device pixels, so a tie is the common case there, and a tie decided by a
last bit puts the two edges a pixel apart. Firefox records that failure: content that lands on
half a device pixel flipped by a pixel with float rounding at large scroll offsets
([bug 2004666](https://bugzilla.mozilla.org/show_bug.cgi?id=2004666), whose answer, origins
quantized to 1/128 of a pixel, WebRender's maintainer there calls "a kludge" to be replaced by exact
arithmetic). The reach is the other answer: it moves the unstable point from the half, which
layout produces, to `0.5 - 1/512`, which it does not. Its size has two bounds. It must exceed
what two `f64` chains of a frame can differ by, under `2^-20` of a pixel for sixteen operations on
coordinates below `2^24`. It must stay below any fraction an author places on purpose. 1/512 is
the step of an `f32` at 16 384 pixels, so a coordinate that took one `f32` operation on its way
(a font metric scaled in `f32`, `paragraph.rs:369`) still agrees with its `f64` twin below that
magnitude.

Only the engine fits. `flui-painting` is below it and keeps no copy of the reach: the engine
fits a paragraph's top and hands `placed_glyphs` whole pixels (§4), so that function, its
other callers and `placed_glyphs_move_with_whole_pixels` are unchanged.

All grid arithmetic is `f64` over the stack's `DMat4`. `device_aabb` (`state_stack.rs:530`),
which narrows to `f32` before a scissor is decided, becomes the `f64` body of `fit_cover` (§4),
and the two functions over it (`:497`, `:574`) go. `snap_device_edges` and `snap_device_point`
lose their last callers (`shapes.rs:149`, `:491`; `state_stack.rs:593`) and are deleted.
`cover_device` loses its caller in the engine (`state_stack.rs:595`) and stays for
`device_rect_covering` (`snap.rs:185`).

The grid is the root target's. An offscreen target at a whole-pixel origin with one texel per
pixel has the same grid. A target at another density (a supersampled tile, a filter's reduced
input) snaps to the root's boundaries mapped into it, never to its own texels: content snapped
against the node of its own cache wobbles against the rest (the first defect bug 2004666
records). A surface with no place on the root target, the 2D list a 3D scene samples as a
texture (`record_isolated_2d_surface`, `painter.rs:941`, on a stack of its own, `:999-1004`),
has its own texels as its grid: the scene's projection resamples it, and no root boundary maps
into it.

### §2 A transform states its motion, and a live source's run cannot end unheard

```rust
// flui-layer; flui-rendering re-exports `TransformMotion`
/// Whether a transform is part of the frame its content snaps in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "ADR-0425 §2: the engine handles both and a third state would be a third snapping rule")]
pub enum TransformMotion {
    /// The transform holds its value: content snaps to the device grid through it.
    AtRest,
    /// A run or a gesture holds the transform: content snaps as if it were the identity.
    Moving,
}
impl TransformMotion { pub const fn when(moving: bool) -> Self; }

pub struct TransformLayer { /* inline 2D affine [f64; 6] or Arc<Matrix4>, TransformMotion, Option<Arc<TransformTrack>> */ }
impl TransformLayer {
    pub fn at_rest(transform: Matrix4) -> Self;
    pub fn moving(transform: Matrix4) -> Self;
    pub fn transform(&self) -> Matrix4;
    pub const fn motion(&self) -> TransformMotion;
    /// The inverse, with this layer's motion; `None` when the matrix is singular.
    pub fn try_inverse(&self) -> Option<TransformLayer>;
}

// flui-rendering
pub struct PaintTransform { matrix: Matrix4, motion: TransformMotion }
impl PaintTransform {
    pub const fn at_rest(matrix: Matrix4) -> Self;
    pub const fn moving(matrix: Matrix4) -> Self;
}
pub struct PaintEffects { /* opacity, clip */ pub transform: Option<PaintTransform> }
impl PaintEffects { pub fn with_transform(self, transform: PaintTransform) -> Self; }
impl PaintContext<'_, A> { pub fn with_transform(&mut self, transform: PaintTransform, f: impl FnOnce(&mut Self)); }
pub enum FragmentOp { /* … */ PushTransform(PaintTransform), /* … */ }
```

`TransformMotion` and `PaintTransform` are exported at `flui::rendering`, beside `PaintEffects`
(`src/rendering.rs:49-52`), and at `flui_sdk::rendering` (`crates/flui-sdk/src/lib.rs:367`), so
an application and an official package can state `Transform::motion`.

`TransformLayer::new` is removed, not deprecated, and no seam that carries a transform scope
takes a bare matrix: `LayerDispatcher::push_transform`
(`crates/flui-engine/src/layers/dispatcher/state_stack.rs`) and `LayerBuilder::push_transform`
(`crates/flui-layer/src/compositor/builder.rs:109`) take a `&TransformLayer` and a
`TransformLayer`, and the scene's link holds the motion (§3). Every site that builds a
transform layer, tests, benches and `crates/flui-hot-reload/examples/scene_render/effects.rs`
included, fails to compile until it states the motion; none can reach the engine through a
wrapper that fills one in. `identity`, `translation`, `rotation` and `scale` stay and are at
rest. `PartialEq` on the layer compares the motion with the matrix. `OffsetLayer` and a node's
`Placement` have no motion: they are at rest. The hit-test path
(`crates/flui-rendering/src/context/hit_test.rs`) keeps its matrix: it draws nothing.

**Every driver of a transform, and what it states:**

| Driver | Carrier | Statement |
|---|---|---|
| `SlideTransition`, `ScaleTransition`, `RotationTransition` and what is built from them: `AnimatedSlide`, `AnimatedScale`, `AnimatedRotation`, `Animate`'s effects (`motion/animate.rs:520-528`), symbol effects (`icon/symbol_effect.rs:732-737`), the parallax page transition (`navigator/parallax_transition.rs:217-221`), Material's fade-forwards, zoom and fade-through pages and the settling run of its drawer (`crates/flui-material/src/page_transitions.rs:266-302`, `:379`; `drawer.rs:953`); the anchored drag (`scroll/anchored_drag.rs:1249`) | `RenderAnimatedTransform` | `moving` while its source's `is_animating()` is true, `at_rest` otherwise, read with the value |
| Material's shared-axis page (`page_transitions.rs:335-347`), the reorderable lift (`crates/flui-widgets/src/reorderable/session.rs:684-700`) | a `Transform` rebuilt per tick | `Transform::motion(TransformMotion::when(…))` from the animations the builder listens to: the route's two, the lift's |
| `AnimatedContainer` (`animated/animated_container.rs:285-289`) | a `Container` rebuilt per tick | `Container::transform_motion(TransformMotion::when(progress.is_animating()))` |
| `InteractiveViewer` (`scroll/interactive_viewer.rs`, over `scroll/scene_gestures/controller.rs`) | a `RenderAnimatedMatrix` | the animation of the place: moving while a gesture or a run of any view moves the controller |
| A gesture that writes a controller with `set_value`: the drawer's drag (`drawer.rs:679`), the back swipe (`back_gesture.rs:125`) | `RenderAnimatedTransform` | `at_rest` on every frame of the drag, because the write ends the run (`controller.rs:974`); the run that settles the panel after the release is `moving`. The gesture's owner stating the hold is a later change |
| any other `Transform`, a `Container`'s transform with no statement, `RotatedBox`, `FittedBox`, the caret's offset (`crates/flui-objects/src/text/paragraph.rs:268`, `editable.rs:429`), `RenderFlow` and any other caller of `PaintContext::with_transform` | `RenderTransform`, `RenderContainer` or a transform scope | `at_rest` |
| the flexible space bar's title (`crates/flui-material/src/flexible_space_bar.rs:277`) | a `Transform` rebuilt as its bar collapses | `at_rest`: its scale follows a scroll offset, which is layout (§6) |
| a child a sliver places under a transform: an item of a list wheel, an item under an effect (ADR-0544 §1) | the sliver's layout, `place_child_under` | `at_rest`: it follows a scroll offset, which is layout (§6) |
| the frame's ratio layer (`crates/flui-rendering/src/pipeline/owner/paint.rs:402-412`), a follower's resolved transform, a placement | a layer | `at_rest` |
| a hero's flight (a `Positioned`, `navigator/hero_flight.rs:14`), `AnimatedPositioned`, `AnimatedAlign`, `RenderFractionalTranslation`, `paint_child_at`, a canvas transform inside a painter | layout or a child offset: no scope | none: part of the rest frame |
| scrolling | layout | none: §6 |

**The sample holds the motion.** `RenderAnimatedTransform` holds one reading of its animation,
`InMotion`: the value, and `is_animating()` read right after it (`Tracked`, ADR-0521 §6). What a change
marks is asked of the pair: a change of the motion alone on a layered value
is a composited-layer update, as a change of the matrix is, and on the identity it marks
nothing, since there is no layer. A value that is not finite keeps the last finite value
and still takes the motion read with it, so a run that ends on such a value
comes to rest. Paint, `paint_effects` and hit testing read the cached pair: no
`is_animating()` of an application's animation runs inside a walk, and a panic in one is
contained where a panic in `value()` is. A paused run is still a run, so its transform stays
`moving`.

**One owner of the layer-or-offset fork.** One function answers whether a matrix is carried as
a layer, and every render object that shows a translation at rest without one asks it:

```rust
// flui-rendering, traits/paint_effects.rs
impl PaintTransform {
    pub const fn new(matrix: Matrix4, motion: TransformMotion) -> Self;
    /// Whether nothing painted through the matrix can occupy a pixel.
    pub fn is_collapsed(&self) -> bool;
    /// Whether a layer carries it: while moving, every matrix but the identity, a pure translation
    /// included; at rest, every matrix that is not a pure translation; a collapsed one never.
    pub fn needs_layer(&self) -> bool;
    /// How far a matrix without a layer moves what is painted.
    pub fn move_without_layer(&self) -> Option<Offset>;
}
// flui-objects
impl RenderTransform {
    /// States whether a run or a gesture is changing the matrix; `AtRest` when never called.
    pub fn with_motion(self, motion: TransformMotion) -> Self;
}
impl RenderContainer {
    /// The transform with the same statement in it.
    pub fn with_transform(self, transform: impl Into<Arc<PaintTransform>>) -> Self;
}
// flui-widgets
impl Transform { pub fn motion(self, motion: TransformMotion) -> Self; }
impl Container { pub fn transform_motion(self, motion: TransformMotion) -> Self; }
```

The hook `transform` of a configuration asks it, for `RenderTransform` and `RenderContainer`.
`RenderAnimatedTransform` keeps a layer for a translation at rest too (`Pose::keeps_layer`): a gesture that writes
its animation states no run, and each of its frames patches that layer in place of painting the boundary
around it. What `RenderFittedBox` shows is always at rest. A move without a
layer is the node's own place: `RenderObject::own_move` reports it and the paint walk adds it, so the
picture and the coordinates read one answer.
A change of the matrix or the motion compares the answer before and after: a layer on both
sides is a composited-layer update, a crossing is a paint. A moving translation therefore
reaches the engine as a `moving` layer, and a rebuilt `Transform` or `Container` that says it
moves is patched per tick where today each tick repaints its subtree. This narrows to a
translation at rest the rule of `crates/flui-objects/ARCHITECTURE.md:598-601` and of
`crates/flui-rendering/ARCHITECTURE.md:713-720` ("A pure translation keeps the no-layer fast
path").

**No change of run ownership on a live source is silent.** The cached motion is a copy of the
source's answer, so the source refreshes it on every operation that changes the answer:

```rust
// flui_animation
pub trait Animation<T>: Listenable + fmt::Debug {
    /// Whether the source owns an active run, including a paused run. While the source lives,
    /// a change of this answer notifies the animation's `Listenable`, as a change of `value()`
    /// does. Disposal ends the answer and calls no listener (ADR-0177).
    fn is_animating(&self) -> bool;
    // …
}
```

Two owners of the answer change; every other animation relays its parent's value
notifications already (`link_parent`, `animation.rs:277-291`; `ProxyAnimation::set_parent`
notifies on every swap, `proxy.rs:133-176`; an `AnimationSwitch` notifies after a hop,
`switch.rs:370`):

- `AnimationController` keeps the answer its value listeners last heard (`heard_animating`,
  recorded by every value notification) and a mark that it changed since (`ownership_unheard`).
  `enqueue_delivery` (`controller/delivery.rs`), which every path that commits a transition
  calls under the state borrow, sets the mark when `run.is_some()` differs from the heard answer
  on a live controller. `drain_delivery` notifies value listeners at each of its exits while the
  mark is set, the yield to a pending settle included, with its latch still held, so a command a
  listener runs appends to the same drain. A round therefore ends with every value listener
  holding the live answer, a run that starts and ends inside one round costs one notification
  at most, and `stop()` and a settle at the call that displaced a run reach value listeners.
- The drag's `DragOffset` (`crates/flui-widgets/src/scroll/anchored_drag.rs`) answers `listen`
  with one `Subscription::joined` over the position's pixel channel and its activity channel
  (`ScrollPosition::add_activity_listener` and `add_activity_listener_with_recovery`), so a
  release with no later pixel write reaches its listeners.

A value listener re-reads what it listens to, so a notification that changed no value costs it
one read of an equal value; a run adds at most two. A listener that calls the application on
every notification compares first: `Dismissible`'s resize listener
(`crates/flui-widgets/src/swipe/dismissible.rs`, `Collapse::start`) reports `on_resize` for a changed
progress only, from the change that brings the rule. An application's `Animation` that owns runs
of its own keeps this rule or leaves its readers with the last answer it notified.

**Disposal stays silent.** A source disposed mid-run answers `false` and calls no listener:
ADR-0177 and ADR-0178 stand. Calling the withdrawn value listeners once more was weighed and
declined. Disposal is reached from the destructors of `AnimatedValue`, `DrivenController` and
`AnimationRegistryRetirement`, the last while the thread unwinds, where an application's listener runs
against a tree that is being torn down and its panic aborts (ADR-0281); calling only from an
explicit `dispose()` leaves those paths silent and gives one operation two rules. A statement
ends at disposal with its reader. A reader's cached motion lives as long as its subscription:
the unmount of a `RenderAnimatedTransform` ends both, and a mount and a change of source read the
pair anew. The framework's owners dispose a source in the unmount that detaches its readers (a
`State` with the transitions below it, a route with its page, an implicit animation with its
transition), which `a_source_disposed_mid_run_leaves_no_moving_layer` (scenario, *new*) holds.
A reader an application leaves mounted over a source it disposed keeps its whole last sample,
matrix and motion: a frozen `moving` translation is sharp, in whole pixels, within half a pixel
of its place, and a frozen moving scale is antialiased, as `main` draws every scale.

**A statement rebuilt per tick is built on the channel its predicate changes on.** When the
predicate of a `Transform::motion` reads an `Animation`, the builder listens to that animation
and the rule above delivers the run's end with nothing to subscribe to. When it reads state of
the view's own, the view owns a notifier, fires it wherever that state changes, and builds on
it. Neither a release at zero speed nor the end of a fling writes the place an interactive viewer
is looked at from, so its controller counts what moves it and tells of the first mover and of the
last (`scene_gestures/controller.rs`); a render object follows it, and nothing is built.

### §3 The engine holds the grid in one value with the transform

```rust
// flui-engine, crate-private, a module of its own (`record/ctm.rs`) with private fields
/// Scale and offset of a transform that is a translation plus a positive axis-aligned scale.
struct ScaleOffset { scale: [f64; 2], offset: [f64; 2] }

#[derive(Clone, Copy)]
enum Grid {
    /// The rest frame is `rest`: a local edge maps onto a device edge. `carry` is the whole
    /// device pixels the moving translations above add.
    Direct { rest: ScaleOffset, carry: [f64; 2] },
    /// A moving matrix above scales, rotates or skews. Edges snap through the rest frame, the
    /// transform with every such matrix left out, and the full transform carries them.
    Carried(ScaleOffset),
    /// The rest frame rotates, skews, reflects or projects: no pixel edge lines up.
    Off,
}

/// The transform a draw uses and where the device grid lies under it.
#[derive(Clone, Copy)]
pub(crate) struct Ctm { draw: glam::DMat4, grid: Grid }
impl Ctm {
    pub(crate) const IDENTITY: Self;
    /// Post-multiplies a matrix with its motion and derives the grid by the table below.
    pub(crate) fn concat(&mut self, matrix: &glam::DMat4, motion: TransformMotion);
}
```

`GpuStateStack` holds one `Ctm` where it holds a matrix (`state_stack.rs:35`), and `Ctm`'s
fields are private to its module, so nothing in the stack's file writes one half of it. Every
writer goes through `Ctm::concat` or replaces the whole value: `translate` (`:305`) and the
test-only `rotate` and `scale` (`:315`, `:340`) concatenate at rest, `concat` (`:326`) takes
the motion with the matrix, `reset` (`:216`) installs `Ctm::IDENTITY`, a save keeps the `Ctm`
(`SavedState`, `:69-72`), and a command's transform, which is installed outside the save
stack, keeps and restores the `Ctm` it replaced (`CommandTransform::parent`,
`dispatcher.rs:58`). `restore_transform(&Matrix4)` (`:334`) has no replacement that takes a
matrix.

| Pushed | Under `Direct { rest, carry }` | Under `Carried(r)` | Under `Off` |
|---|---|---|---|
| at rest, a translation plus a positive axis-aligned scale (a placement, a chunk's origin, a command's own transform, the ratio layer) | `rest ∘ m`, `carry` kept | `Carried(r ∘ m)` | `Off` |
| at rest, any other matrix | `Off` | `Off` | `Off` |
| moving, a pure translation `t` | `rest` kept; `carry` plus `fit(rest.scale × t)` on each axis, which `draw` takes too | likewise in the rest frame | `Off`; the matrix as it is |
| moving, any other finite matrix | `Carried(rest)` | `Carried(r)` | `Off` |

A moving translation therefore reaches the target in whole device pixels, and those pixels are
never summed into the rest frame's offset. One function of `Ctm` splits it into whole pixels
and a fraction, for the recording key, the replay's pixel origin, a paragraph's placement
on the grid (ADR-0430 §1) and `fit_edges`: under `Direct` a local coordinate
`x` lands on `carry + whole(rest.offset) + fit(rest.scale × x + fraction(rest.offset))`, so
the number that is fitted has the same bits in every frame of the motion and for every caller.
Each box keeps its size, shared edges stay shared, a hard clip moves as a scissor, glyphs keep
their rows and bins, and the chunk recordings replay through the whole-pixel splice ADR-0304 §9
already has. The source cannot do this rounding: only after composing is the device scale
known, an ancestor's zoom and the ratio included (ADR-0306, drivers).

A moving matrix that scales or rotates carries content that was fitted in the rest frame: at
the identity the frame equals the settled one, so a scale or rotation that starts or ends there
moves no edge. Under `Carried` nothing is on the target's grid and edges are antialiased. The
rest frame of a moving matrix is the identity because that is where the framework's transitions
start or end. A source could instead state the matrix it will rest at, and no edge would move
at any end; a gesture has no such matrix, `Animation` does not expose a run's target, and a
target that is replaced mid-run would snap content to a frame that never comes. WebRender
makes the same assumption and leaves the same question open
(`calculate_snapping_transform`, `spatial_tree.rs:1253-1255`). A non-finite matrix makes the
grid `Off` and is refused where it is today.

Hit testing and semantics keep the true matrix
(`Pose`, which the hook `transform` answers), so a moving
translation is painted within half a device pixel of where it is hit. A follower is resolved
from the true matrices (`crates/flui-layer/src/tree/follower.rs:93-178`) and is at rest: under
a moving leader its edges snap anew each frame, within one device pixel of where the leader is
drawn.

**Footprints.** A fitted edge of a rectangle is the floor or the ceiling of the coordinate it
came from, so a settled rectangle lies inside the outward-rounded footprint ADR-0304 §4
computes from the unsnapped bounds. Two things land further. The second widens the kernel, in
device pixels, where the scene maps a scope out:

- A paragraph's row takes two roundings (§4) and can land one device pixel from its unsnapped
  place. The box its glyphs ink within has a margin of two logical pixels and a twentieth of an em
  on every side (`GLYPH_INK_MARGIN`), which holds that pixel and the one a bitmap rounds out by
  wherever a logical pixel is a device pixel or more. A kernel of one for each content that holds a
  paragraph was weighed: a clip over a scope with a kernel damages the clip's whole rectangle, and
  most text stands under a clip. Below that scale the margin is short (`docs/gaps.md`).
- A moving translation adds a rounding to everything below it. The link the scene maps through
  borrows the layer, which states the motion (`Link::Matrix`, `scene/geometry/links.rs`), and the
  two functions that walk links, `Scope::through` (`scene/geometry/scope.rs`) and
  `map_out_spread` (`scene/geometry/chain.rs`), add one device pixel for each moving translation
  they cross. Every path that maps out reads the links: the cull, a placement's damage, and
  `entry_reach` of a child boundary that is repainted alone. Nothing is stored on the layer, so a
  flip leaves nothing stale; an
  ancestor's stored kernel follows from the version, as ADR-0304 §4 has it, so it loses the pixel
  when the motion ends.

A moving matrix that is not a translation adds half a pixel times its largest scale, rounded
up, once `Carried` is built; until then it is drawn at its true matrix and adds nothing.

**Recording key.** `RasterKey` (`key.rs:57-60`) gains the grid's variant, and under `Direct`
its bits are the rest frame's: `rest.scale` and the fraction of `rest.offset`. Two frames that
fit geometry differently never share a recording, and a carried translation changes no bit of
the key.

The fraction of a chunk's translation, under either grid, stands on a lattice of 2^-20 of a
device pixel (`Ctm::settled`), and the chunk is recorded under the settled transform, so a
recording and its replay start from one fraction. Without it a row scrolled by whole device pixels
misses its recording at a ratio that has, or whose inverse has, no finite binary form: its place is
a product and a sum of rounded numbers, whose last bits differ from frame to frame. A step holds
those bits and little more. A coarse one parts edges: at 1/1024 a row that ends at 100.498 and the row that begins there
fit a device pixel apart, since the second settles across the point the fit turns at. Damage needs
no margin for the half step: it moves the fit of an edge only near that point, and covering bounds
hold the whole pixel around it.

### §4 Every pipeline takes its rectangle through one function

```rust
// flui-engine, crate-private
/// A rectangle on the grid, which only a `Direct` grid yields. `device` is its image, on
/// pixel boundaries; `local` is the rectangle the drawing transform maps onto `device`.
struct Fitted { local: Rect<f64>, device: Rect<f64> }

/// Why a carrier draws geometry that did not go through the grid.
enum NotSnapped {
    /// The grid is not `Direct`, or the rectangle is not finite.
    Grid,
    /// An axis is thinner than one device pixel.
    Thin,
    /// A curve, an oblique line or a path: no edge parallel to an axis.
    Shape,
}

impl GpuStateStack {
    /// Content: each edge to its boundary.
    fn fit_edges(&self, rect: Rect<f64>) -> Result<Fitted, NotSnapped>;
    /// A ring or a stroke's ink: every edge of both rectangles as content, so the inner edge
    /// lands where a fill at that coordinate lands. A side that has a width and whose two
    /// edges land on one boundary takes one device pixel inward. `Err(Shape)` when `inner` is
    /// not inside `outer` on every side.
    fn fit_ring(&self, outer: Rect<f64>, inner: Rect<f64>) -> Result<(Fitted, Fitted), NotSnapped>;
    /// A bound, under every grid: the `f64` bounding box of the rectangle's corners under the
    /// drawing transform, floor of the minimum and ceiling of the maximum.
    fn fit_cover(&self, rect: Rect<f64>) -> Rect<DeviceCoord>;
}
```

The table is exhaustive by construction. `GridRect` has no other constructor, and a constructor
that carries a rectangle takes one of two things. The ones that bake a rectangle parallel to
the axes take a `&Fitted`: `RectInstance::rect` and `rounded_rect_corners`
(`record/instancing.rs:92`, `:133`) and the four-vertex route. The ones that draw between
pixels take the geometry with the `NotSnapped` that sent the draw there:
`with_affine_transform` (`instancing.rs:159`) and the tessellator's entries. One that serves
both (`ImageQuad::try_new`, `batches/images.rs:83`; `ValidatedClip::rect`,
`record/clip_geometry.rs:204`) takes the `Result`. A new carrier states one or the other, each
draw decides once, before it chooses a route, and `rg 'NotSnapped::'` lists every route that
draws between pixels. The `Carried` change adds `NotSnapped::Carried(Rect<f64>)`, the rectangle
fitted in the rest frame, for the affine routes.

`every_axis_aligned_pipeline_lands_on_pixel_edges` holds what comes out. `fit_edges` is four
multiply-adds and four floors, reads no history and allocates nothing. `is_translate_scale`
(`state_stack.rs:485`) is deleted: its three readers ask `fit_edges`, so under a moving scale,
whose matrix is a translation plus a positive scale and whose grid is not `Direct`, nothing
snaps in the moving frame. Three rules hold on every row:

- **An axis thinner than one device pixel is not snapped.** Its two edges could round to one
  boundary and the fill would vanish at some phases and show at others. It keeps its coverage.
  A ring's side is the exception: its outer edge is shared with the box under it and has to
  fit, so a thin side is one device pixel at every phase.
- **`Paint::anti_alias` no longer decides snapping.** It selects the aliased instance flag as
  before. A snapped edge has coverage 0 or 1 with either setting.
- **A clip is one rectangle.** The clip link stores `GridRect::local`, so the mask the chain
  evaluates and the scissor beside it cut at the same edge.

| Pipeline | Carrier at `8803f09` | What goes through the function | Not snapped |
|---|---|---|---|
| Rectangle fill | an instance (`shapes.rs:136-203`); for a blend other than `SrcOver`, four vertices to the supersampled tile or the tessellated batch (`:204-264`) | `fit_edges`; the instance and the vertices take its corners | |
| Rounded rectangle and rounded superellipse fill | an instance (`:300`, `:455-509`) | `fit_edges` on the bounds; radii as recorded, clamped to the fitted size | the corner curves |
| Ring of two concentric shapes (`DrawOp::DRRect`, how a uniform border is painted) | the tessellator (`draw_drrect`, `:991`) | `fit_ring` on the two shapes' bounds; the tessellator takes the fitted shapes | corner curves; a ring whose inner shape leaves its outer one |
| Band of a border whose sides differ (`DrawOp::Border`, ADR-0561) | an `EllipticalRectInstance` (`record_border`, `elliptical_rings.rs`) | `fit_ring` on the outer edge and the hole; `fit_edges` on the outer edge of a band without a hole | corner curves; the band about a circle of one colour, which stands where the circle does |
| Stroke of a rectangle or a rounded rectangle | the tessellator (`:266-290`) | `fit_ring` on the outer and inner bounds of the ink; a dash or a bevel of a rectangle, and a dash of a rounded one, is stroked about the middle of the fitted ink, at its width | the shape of a join; a hairline stroke; a dash or a bevel whose sides fit to different widths or that leaves no hole, and a bevel of a rounded rectangle; a stroke of any other path |
| Line | undashed, solid and `SrcOver`: an oriented quad (`try_draw_sdf_line`, `paths.rs:46-51`, `:555`, built by `with_affine_transform` at `:693`); any other: the tessellator | parallel to an axis, with butt or square caps, or dashed: the ink rectangle through `fit_edges`, drawn as a rectangle instance in the solid case, and with its dashes stretched as it is otherwise (ADR-0629). A hairline (width 0) is the one device row or column that holds its centre line | an oblique line; round caps of a line without dashes |
| Gradient or other shader fill | the fill's carrier | `fit_edges` on the geometry; shader coordinates keep the unfitted local mapping, so stops do not move when the box snaps | |
| Image, image region, texture | a quad (`ImageQuad`, `images.rs:76-83`) | `fit_edges` on the destination; the source maps onto the fitted destination, so an image at one texel per pixel is sampled at texel centres | |
| Repeated image | one quad for each tile (`images.rs:344-368`) | `fit_edges` on the destination and on each tile, so two tiles share the edge between them | |
| Nine-slice | quads | `fit_edges` on the destination and on each slice, so two slices share the edge between them | |
| Hard rectangle clip | a scissor (`state_stack.rs:590-604`) and a clip link (`transform_clip.rs:140-163`) | `fit_edges` for both; off `Direct` the link as recorded, and the scissor the pixels whose centre it holds (`held_pixels`), or for one that is turned `fit_cover` around the draw's slot (ADR-0489) | |
| Antialiased rectangle clip | a clip link | `fit_edges`; a rectangle on whole pixels is a scissor too, since its coverage is 0 or 1 | off `Direct`, or thinner than a pixel: the draw's slot, or a mask, holds the coverage inside `fit_cover` |
| Rounded and superellipse clip | a clip link, and a per-draw slot where the slot is the shape | `fit_edges` on the shape's bounds; `fit_cover` for the scissor in front of it (`clip_rect_enclosing`, `:477-479`) | corner curves |
| Bounds of a backdrop filter | a clip link of its composite | `fit_edges`, as the fill that tints the panel: the link is hard, so at a tie its first column would be one before the fill's | |
| Bounds of a saved layer (`DrawOp::SaveLayer`) | a clip link of its composite and the region it composites over | `fit_edges` for both, as a backdrop's | |
| Path clip bounds, blur and filter bounds, offscreen targets | a scissor or a target's rectangle | `fit_cover`. A site that already holds a device rectangle and has no stack keeps `geometry::cover`, the same floor and ceiling: `layers/compositor.rs:269`, `:280`; `replay.rs:864`; damage in `flui-layer` (`scene/geometry.rs:440`) | |
| Outer shadow of a box without a blur (`DrawOp::BoxShadow`) | the rounded rectangle fill's carrier | as that fill, at the shadow's offset. A `BoxShape::Circle` records its sharp shadow as the circle it is, drawn where it stands as the circle over it is | the corner curves |
| Shadow or blur with a sigma above zero | its bounds | `fit_cover` | the blurred shape |
| Inset shadow | an instance clipped to the box's silhouette (`draw_box_shadow`, `paths.rs`) | `fit_edges` on the silhouette's bounds, so it is cut where the box's fill ends | the blurred shape; the silhouette of a circle in one colour, which the command says (`EdgePlacement::AsRecorded`), as its fill is not fitted |
| Text and its shadow (`painter/draw.rs:300`) | glyph quads placed by `placed_glyphs` (`paragraph.rs:359`) under `Direct` with one scale on both axes; under any other grid, and under `Direct` with two scales, the affine placement (`text.rs:82-131`, `:305`) | the engine fits the paragraph's top, `whole + fit(scale × y + fraction)` in `f64`, and passes it as the whole part of the cross axis with a zero offset; a run on the affine placement starts at the same row; `placed_glyphs` adds `round(baseline × scale)` per run and keeps its floor, of zero. The terms stay apart, so a recording and its replay at another whole pixel place glyphs from the same bits | the main axis, which keeps its quarter-pixel bins; under the affine placement the baselines within the paragraph, and all of it off the grid |
| Oval, circle (with a circle's border of sides that differ, a band about its centre, and the clip of its image, a path), arc, path, points, vertices, atlas, a 3D scene | their instances and tessellations; a circle under a similarity is a box in device pixels whose edges are not fitted (`RectInstance::disc`) | | all of it |

"Rounding to the device grid" of `crates/flui-engine/ARCHITECTURE.md` ("hard edges snap, bounds cover") becomes
"content edges fit, bounds cover", with this table.

### §5 A width is made whole where it is authored, and the engine fits edges

The engine has no width rule. It fits a ring's outer and inner edges as edges (§4), so the
inner edge of a border and the edge of a child inset by the border's width are one boundary at
every ratio and under every scale. A device width floored in the engine from
`scale × (inner - outer)` was weighed and declined. At ratios 1.5 and 1.75 a border of one
logical pixel floors to one device pixel while the child's edge fits two pixels in, which
leaves a row covered by neither: `main` draws no such row, and Firefox shipped it and fixed it
([bug 2074176](https://bugzilla.mozilla.org/show_bug.cgi?id=2074176), a regression of bug
2004666's change). A difference of two edges also floors unequally on two sides, since
`W - (W - w)` is not `w` in its last bit. Fitted as edges, the sides of a border whose width
is not whole in device pixels can differ by one pixel, each sharp. Whole and equal sides come
from the width:

- **In painting.** `flui-painting` resolves a border's widths before it paints, each from the
  one expression `ratio × width`, and places the inner edge at the outer edge moved by the
  resolved width. The part of a side that `BorderSide::stroke_align` puts outside the box is a whole
  number of device pixels too, so the band stays on the grid the box's own edge is fitted to. This
  holds for a ring and for the four rectangles of a border with unequal sides
  (`paint_border`, `box_decoration_paint.rs`) alike. A whole number of device pixels moves a fit by
  itself, so under the ratio layer the engine's two fitted edges are that many pixels apart on
  every side:

  ```rust
  // flui_foundation::geometry
  /// A width that is a whole number of device pixels at the ratio it was resolved for, in logical pixels.
  pub struct StrokeWidth(f64);
  /// `width` at `ratio`: one device pixel for a width in (0, 1] and for zero, the floor above.
  pub fn resolve_stroke_width(width: f64, ratio: DevicePixelRatio) -> StrokeWidth;

  // flui_painting::styling
  impl Border { pub fn resolve(&self, ratio: DevicePixelRatio) -> ResolvedBorder; }
  impl ResolvedBorder { pub fn insets(&self) -> EdgeInsets; }
  ```

  `paint_border` and the decoration painters take a `ResolvedBorder`; an authored `Border` has no
  paint and no insets. A render object that only paints a border resolves it in `paint` with
  `PaintContext::device_pixel_ratio()` (`crates/flui-rendering/src/context/paint.rs:583`).
- **In layout.** A render object that derives an extent or an inset from a width resolves it in
  layout and keeps the `ResolvedBorder` for its paint, so the inset and the painted band are one
  number. Blink moved this rounding from paint to layout for the gap it left between a parent's
  border and a child's background
  ([intent, M108](https://groups.google.com/a/chromium.org/g/blink-dev/c/0uq_S5p6uZg)). The
  ratio reaches layout through the layout contexts (box, sliver, dry layout and intrinsics):
  `device_pixel_ratio()` reads the presentation's store (ADR-0415 §3) and sets a flag on the
  node, and `PipelineOwner::set_device_pixel_ratio`
  (`crates/flui-rendering/src/pipeline/owner/layout_inputs.rs:223`) marks every flagged node
  for layout when the ratio changes, which drops the node's cached dry layouts and intrinsics
  with it. The flag is set by a read in any of the four contexts and is never cleared while the
  node lives, so a result cached from a read cannot outlive its invalidation; a node that stops
  reading the ratio is laid out once more than it needs at the next change of ratio. A node
  does not carry a layout to a presentation at another ratio: a global key's element is
  unmounted before another owner mounts it
  (`crates/flui-view/src/owner/global_key_scope.rs:202-204`). Layout has no other way to read
  the ratio.
- No render object folds a border's width into layout today (`container.rs:61-66`). The first
  that does (a border inset for `Container`, the extent of `Divider`) uses this route.
- Under a scale above the ratio layer a resolved width is no longer whole in device pixels, and
  the sides of a band can differ by one pixel there. No strip opens: both edges still fit as
  edges.

### §6 A viewport lays out at a whole device pixel of its scroll offset

"Scroll offsets snap as translations" (ADR-0098 §6) has no transform to act on, because a
scroll offset is a layout input. The rule moves to the one place a viewport reads the offset it
lays out from:

```rust
// flui-layer, src/track/scroll.rs
/// The ends of the scroll range a viewport published last.
pub struct ScrollRange { min: f64, max: f64 }
impl ScrollRange {
    /// The offset's position on the device grid of `ratio`, and never past an end the
    /// position itself is within.
    pub fn layout_pixels(self, pixels: f64, ratio: DevicePixelRatio) -> f64;
}
```

Every viewport reads its offset through the rule alone: `RenderViewport` and
`RenderShrinkWrappingViewport` for each attempt of their walk, and `RenderSingleChildViewport`
once its box is measured. So the snap is the viewport's and not each implementor's:
`ViewportOffset` and `ViewportLayout` keep their signatures, and `FixedViewportLayout`,
`ScrollPosition` and an application's offset change nothing. The function answers
`ratio.from_device_px(snap_device(ratio.to_device_px(p)))`, held within the range when `p` is
within it and past an end when `p` is, and an offset that is exactly an end as it is: the ends are the one place laid out
off the grid, and the last row meets the viewport's end with no strip past it and nothing cut.
`ViewportLayout` has no getter for the extents, and none is added: they are the viewport's own,
the range it published last. Before a walk's first attempt that is the last layout's, so content
that grew is laid out at the old end in that attempt; a range that moves the place an attempt was
laid out at asks for one more, within the same layout. Corrections apply to the exact position, and
`ViewportOffset::pixels()`, the metrics and the physics keep it. The viewport reads the ratio
from its layout context (§5), so it is laid out again when the ratio changes. Slivers then
move by whole device pixels, every row keeps its device size, and a chunk that is not
repainted replays its recording. Under a scale above the ratio layer the step is not whole and
rows can differ by a pixel while they scroll.

`RenderSingleChildViewport` lays out one box and holds no `ViewportCore`. It places that box at
the same position by the same rule, against the extent the box has in that layout, since the box
is measured before it is placed.

The other place is a transform: layout keeps the exact offset and the translation the scene holds
is snapped. WebRender snaps there, in its spatial tree, before the offset enters a transform
(`snap_offset` and `set_scroll_offsets`, `spatial_node.rs:231-276`), and Firefox has an open bug
that asks whether its alignment in layout is still needed beside it
([bug 1774315](https://bugzilla.mozilla.org/show_bug.cgi?id=1774315)). A viewport holds its scroll
in one layer ([ADR-0622](ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md)),
and the snap stays in layout all the same: slivers are laid out from the offset, so layout is its
reader on the frame path, and the layer holds the offset that layout used. It asks the same rule itself
only for a time the next frame is late for ([ADR-0639](ADR-0639-a-run-of-a-scroll-states-the-way-ahead-of-it-and-the-raster-side-drives-it.md) §3). Snapped in the layer
alone, a sliver would answer hits, semantics and pinned edges for a place up to half a device pixel
from the one it is drawn at.

### §7 When motion starts and ends

Each line follows what a reading of `RenderAnimatedTransform` marks and the updates of
`RenderTransform` and `RenderContainer`.

- **Start on the identity.** The sample leaves the identity, which adds the layer: the
  enclosing boundary paints once, and the layer it gains is `moving`. No edge
  moves on that frame beyond the motion's own step, because the carry starts at zero.
- **Start from another settled value.** The layer becomes `moving`: a changed effect, which
  damages its old and new bounds (ADR-0304 §4). An edge can move by one device pixel, as at an
  end.
- **End off the identity.** The run's last notification carries `at_rest` (§2). One changed
  effect, one damage, and the chunks under the layer are recorded under the settled key.
  Under `RenderAnimatedTransform` no render object paints; a `RenderTransform` or
  `RenderContainer` whose translation comes to rest gives its layer up, which is a paint of its
  boundary.
- **End on the identity.** The layer disappears, which is a paint of the enclosing
  boundary, as a run that crosses the identity midway pays twice today.
- **How far an edge moves at an end.** Not at all on the identity: the last moving frames and
  the settled frame snap alike. Otherwise each edge of a translation lands on the boundary
  nearest its true position, at most one device pixel from where the last moving frame drew it;
  the scope's origin moves by at most half. Until `Carried` is built, a scale or rotation is
  unsnapped while it moves: when it starts and when it ends an edge moves by up to half a
  pixel and a paragraph's row by up to one, as its glyphs change between the row placement and
  the affine one.
- **State.** The motion has one owner at each level: the source's answer, the sample of the
  render object, the layer value in the scene, the link a footprint maps through, the `Ctm` on
  the engine's stack. Three of them outlive a frame, and each is refreshed by the level above
  it: the sample by the frame that follows the source's notification, `RenderTransform`'s motion by the
  rebuild that states it, the layer by the mark the sample's change sends. A scope's stored kernel is refitted by
  every patch that changes what it was folded from (ADR-0304 §4). The link and the `Ctm` are built in
  the frame that reads them.

### §8 A clip under a scale below 1

The pixel a clip's edge shares with content it cut away is a device pixel, and a node does not
know the scale above it. Snapping does not remove the pixel: a rectangle clip's snapped edge
can keep a pixel that unsnapped ink (a glyph, a curve) outside the clip partly covers.

- **Stored bounds.** A node's stored bound and a content's bound are kept twice:

  ```rust
  // flui-layer, crate-private
  struct StoredBounds {
      /// For a chain that scales by 1 or more: a clip that cut content away whole keeps the
      /// strip within one device pixel of it, by the scales inside the content (today's bound).
      unshrunk: Bounds,
      /// For a chain that scales by less than 1 anywhere, turns or shears: such a clip is
      /// kept whole.
      shrunk: Bounds,
  }
  ```

  The cull and the footprint of a placed or slotted node already map through the chain above
  the node; they read `shrunk` when that chain scales by less than 1 or keeps no upright rect
  upright (ADR-0304 §4: a turned pixel reaches beside the corner of what a clip shows). `shrunk` is
  the limit of the strip as the scale falls, so it is right at every scale and turn and
  over-reports, which ADR-0304 §4 allows. Nothing is recomputed when an ancestor's transform
  changes.
- **Paint.** A boundary keeps, on its paint record, how much wider the `Edge` (`reach.rs:37`)
  of its slot is than the edge at its parent boundary's root: a property of the parent's
  content, written by the parent's walk where it places the boundary, which is the only paint
  that can change it. A boundary painted alone multiplies the kept factors of the boundaries
  above it where it reads `Edge::at(ratio)` today
  (`crates/flui-rendering/src/pipeline/owner/paint.rs:1383`), so a clean boundary several levels
  down holds no copy that an ancestor's paint would have to refresh. Under an ancestor's effect
  transform the edge is `Edge::UNMEASURED`, as it is inside one content. A walk that places a
  boundary under a wider factor than the one it kept marks that boundary and the boundaries
  below it for paint: one of them may have left a child out by the narrower measure.

### What changes in accepted records

The `Supersedes` header of this record and the `Superseded-by` header of each record below name
the clauses quoted here. Every clause of these records
that is not quoted here stands. ADR-0177 and ADR-0178 are not changed: a disposal calls no
listener (§2).

Changed:

| Record | Clause | What it becomes |
|---|---|---|
| ADR-0098 §6 | "It is computed so that the float just below one half rounds to 0." | Stands for `snap`, `snap_device` and the extents built on them. A content edge within 1/512 of a pixel below a half rounds up (§1) |
| ADR-0098 §6 | "Snapping happens in raster-target coordinates, after the ancestor transforms are composed, and only when the composed transform is a translation plus a positive axis-aligned scale." | The transform that decides is the rest frame: the composed one with every moving matrix left out (§3) |
| ADR-0098 §6 | "Under rotation, skew or perspective, content is antialiased and not snapped." | Stands for a rest frame that rotates, skews or projects. Under a moving rotation or scale, content is fitted in its rest frame and carried, antialiased (`Grid::Carried`) |
| ADR-0098 §6 | "A layer whose transform is animating composites at its fractional offset and is not re-snapped each frame." | It is not re-snapped each frame, which is the rest frame. A translation is carried in whole device pixels: the clause describes a compositor that holds the layer as a texture, and this engine draws a layer's content into its parent's target, where a fractional offset puts every pair of abutting fills under the scope at the blend measured above on every frame of the motion, with every glyph resampled |
| ADR-0098 §6 | "Text snaps each run's baseline origin once, on the cross axis only" | Two roundings: the paragraph's top fits as an edge and each run's baseline is whole rows below it, so a box and a paragraph at one coordinate share a row and a paragraph moved by whole pixels keeps its glyph keys (§4) |
| ADR-0098 §6 | "Layout snaps one thing: border and stroke widths" | Two: a viewport also reads its scroll offset on the device grid (§6) |
| ADR-0098 §6 | "At paint, the inner edge is the snapped outer edge minus the resolved width." | Painting places the inner edge at the outer edge moved by the resolved width and the engine fits both edges. Under the ratio layer that is the clause's boundary, since a whole number of pixels moves a fit by itself; under a further scale each edge fits where it lies (§5) |
| ADR-0098 §5 | "`pub fn snap_device_edges(rect: Rect<DeviceCoord>) -> Rect<DeviceCoord>;`" | Deleted with `snap_device_point`: content edges go through the engine's grid, and nothing else snapped a device rectangle (§1) |
| ADR-0304 §4 | "Its kernel is how far, in device pixels, the filters in the subtree spread past those bounds once mapped" | Also one device pixel for each moving translation on the chain a scope is mapped through, added where the chain is walked (§3) |
| ADR-0304 §4 | "A stored bound takes the chain above its node at a scale of 1 or more" | A stored bound is kept for both cases, and a chain that scales below 1 reads the one that keeps such a clip whole (§8) |
| ADR-0304 §9 | "`RasterKey` is the canonical bits (ADR-0098 §4) of the linear part of the chunk's device transform and of the fractional part of its translation; the integer part is applied at replay" | Under `Direct` the bits are the rest frame's, with the grid's variant; the carried whole pixels are applied at replay with the integer part (§3) |
| ADR-0490 §3 | "at a content's root it is a device pixel at the pipeline's pixel ratio" and "A scale the scene applies above the content is the one case the walk cannot see" | At a content's root it is the edge of the boundary's slot, from the factors the boundaries above it keep (§8) |
| ADR-0490, Consequences | "Bad, because a scale below 1 that the scene applies above the content […] is not known to a paint." | Removed: the paint knows it through the kept factors (§8) |

Made exact:

| Record | Clause | How |
|---|---|---|
| ADR-0098 §6 | "Scroll offsets snap as translations." | A scroll offset is a layout input and no translation holds it, so it snaps where the viewport reads it (§6) |
| ADR-0098 §6 | "Border and stroke widths are resolved to whole device pixels during layout" | For a width layout reads. A width that is only painted is resolved at paint by the same function (§5) |
| ADR-0098 §6 | "A ratio change invalidates layout" | It lays out the nodes that read the ratio (§5) |
| ADR-0098 §6 | "Every pipeline goes through these functions: solid, gradient, image, clip and blur." | The functions are the engine's three, and §4's table is the list of pipelines |
| ADR-0193 | "Consumers inspect the value for position, `is_animating()` for ownership of a run (including a paused run)" | On a live source a change of that answer notifies the animation's `Listenable` (§2) |
| ADR-0415 §3 | "`PipelineOwner::set_device_pixel_ratio` stores the ratio and republishes semantics at it" | It also marks for layout the nodes that read the ratio in a layout context (§5) |

### What each change builds

Three changes build the core, in this order, and each lands alone. The first two move no
pixel. What the third draws worse than `main` until a later change is the "Until then" column
below. Each change's tests are the rows of "Targets" with its name and its list in
"Confirmation".

- **The animation change** builds §2's rule in `flui-animation` and its two adapters: the
  controller's comparison, the drag's notifier, the gate in `Dismissible`. It names nothing of
  the engine. It moves each test of `flui-animation` that counts value notifications across a
  `stop()` or the start of a run, and states for each why the old count was the defect. It
  rewrites `crates/flui-animation/docs/ARCHITECTURE.md:140-146` and `:199-202` (when value
  listeners are notified).
- **The statement change** builds the rest of §2: `TransformMotion`, `TransformLayer`,
  `PaintTransform` and their exports, the sample, `PaintTransform::needs_layer` and its callers,
  every driver's statement, the motion of the viewer's controller. The engine reads a layer's matrix and not
  yet its motion, so no pixel moves; a moving translation of `RenderTransform` and
  `RenderContainer` becomes a layer. It rewrites `crates/flui-objects/ARCHITECTURE.md:596-617`
  and `crates/flui-rendering/ARCHITECTURE.md:713-720` (the translation rule §2 narrows).
- **The grid change** builds §1, §3 without `Grid::Carried` (with the link's motion, its pixel
  and the key), §4 and the pixels of §7. Until `Carried` exists a moving matrix that is not a
  translation makes the grid `Off`. It moves every readback that sampled an antialiased
  axis-aligned edge and states for each why the old expectation was the defect. It rewrites
  `crates/flui-engine/ARCHITECTURE.md` ("Rounding to the device grid", which named
  `is_translate_scale`) and its open item; `docs/gaps.md:1059-1065`
  (the seam's entry closes) and `:752` (it names `snap_device_edges` as existing);
  `crates/flui-objects/ARCHITECTURE.md:1210-1212` (it links the entry that closes);
  `crates/flui-native/platform-parity.toml:490-494` and `docs/platform-parity.md` from it, with
  a new row for the run "Consequences" owes; the comment of `.github/workflows/ci.yml:846-852`;
  `crates/flui-painting/ARCHITECTURE.md:254-258` (what the engine hands `placed_glyphs`); the
  module comment of `crates/flui-foundation/src/geometry/snap.rs:1-19` (content edges go
  through the engine's `fit`); `changelog.d/engine-render-graph.md:3` (it announces
  `snap_device_edges`, which no release carried); the module comment of
  `tests/sliver_clip_readback.rs`. `changelog.d/claude-github-issue-1352-ff8d6e.md:15` names
  only functions that stay.

[Accepted ADR sections not built yet](../gaps.md#accepted-adr-sections-not-built-yet) holds one bullet
for each of those three and for each row below, titled by the row's bold name. The rows are
changes of their own, in this order. The first two need nothing of the grid change and may
land before it; one that does never shows its "Until then".

| Part | Why it waits | Until then |
|---|---|---|
| **ADR-0425 §2, held gestures**: the owner of a gesture that writes a controller states the hold, through an `Animation` over the controller that answers `is_animating()` while the gesture is down, as the anchored drag's `DragOffset` does: the drawer's drag and the back swipe, which knows its gesture already (`back_gesture.rs:112`) | `set_value` ends the run, so no source answers for the finger, and each owner is a change of one widget | Each frame of such a drag is at rest. At a fractional ratio a box under the panel can change its device size by one pixel between frames, where `main` draws it antialiased, and every chunk under it is recorded again, as on `main`. The run that settles the panel is `moving` |
| **ADR-0425 §6, scroll**: §6 with the layout contexts' `device_pixel_ratio()` and its flag (§5) | It touches layout alone and the seam closes without it | At a fractional ratio a row whose device height is not whole can differ by one device pixel between two frames of a fling or an animated scroll; at a whole ratio no size changes |
| **ADR-0425 §3, `Carried`**: `Grid::Carried` with its kernel, its key and `NotSnapped::Carried` | It needs glyph quads carried by an affine from their rest placement, and changes only the first and last frame of a scale or rotation | A moving scale or rotation is drawn unsnapped, its text through the affine placement; §7 says how far an edge and a row move at its ends |
| **ADR-0425 §5, widths**: `StrokeWidth`, `ResolvedBorder` in painting and the first layout readers of a width | No layout reads a width today, and a width made whole in the engine alone opens a strip against an authored inset (§5) | A border's sides can differ by one device pixel at a fractional ratio: a logical pixel is one device pixel on one side and two on the opposite one at 1.5, where `main` draws 1.5 blurred on each. Every edge is sharp and meets a child inset by the authored width |
| **ADR-0425 §8, a scale below 1**: §8; it closes `docs/gaps.md:793-800` and rewrites ADR-0304 §4 and ADR-0490 as "Changed" lists | It touches stored bounds and the paint walk only, and no pixel of the grid change depends on it | The pixel a clip's edge shares lacks the child that a boundary's paint left out |
| **ADR-0425, layout-driven moves**: `AnimatedPositioned`, `AnimatedAlign` and a hero's flight place their child on the device grid, as §6 does for scrolling; a `RenderFlow` delegate states the motion of a child's matrix | Each is a change of one widget | A box they move can differ by a pixel between frames at a fractional ratio |
| **ADR-0425, followers**: a follower composed from the carried offsets of its leader's chain | The resolver works below the common ancestor and does not know the device scale above it (`follower.rs:93-178`) | Under a moving leader a follower sits within one device pixel of it and re-snaps each frame |
| **ADR-0425, texture scopes**: a moving scope that is already a texture (a group opacity, a filter) composited at its fractional offset with linear sampling | It restores sub-pixel motion where it costs no pass; it needs the offscreen path to accept a fractional origin and a readback that tells the two apart | It moves in whole pixels like any other scope |

### Consequences

- Good, because a settled frame has no antialiased axis-aligned edge and the seam row passes.
- Good, because a slide and a drag keep every box's size and replay their recordings; on
  `main` each fractional step records every chunk under the scope again.
- Good, because forgetting the statement costs at most one device pixel of size between two
  frames, and a statement cannot outlast the run of a live source: the run's end is a
  notification of the channel the statement was read on.
- Good, because a rebuilt `Transform` or `Container` that states its motion is patched per
  tick where it is repainted today.
- Good, because no node keeps history, no frame is scheduled to detect rest, disposal runs no
  listener, and the engine has one rule for an edge and none for a width.
- Bad, because a directly drawn translation moves in steps of one device pixel: at a ratio of 1
  a motion slower than one pixel a frame advances unevenly, most visibly over the last frames
  of an ease-out, while a layout-driven move beside it does not step. Firefox has the
  complaint open ([bug 739176](https://bugzilla.mozilla.org/show_bug.cgi?id=739176)), and
  Flutter's raster cache has the property for the layers it holds as textures
  (`RasterCacheUtil::GetIntegralTransCTM`). No test tells an even step from an uneven one, so
  the grid change adds the row `moving-translations-step-in-whole-pixels` to
  `crates/flui-native/platform-parity.toml`: a run owed on a display at a ratio of 1, of the
  drawer, a page slide and a slow `SlideTransition`.
- Bad, because the end of a translation off the identity can move an edge by one device pixel,
  motion that is no transform scope (a child painted at an offset, a layout-driven move) is not
  seen at all, and a scroll or such a move under a scale above the ratio layer re-snaps each
  frame.
- Bad, because a finger that drags a panel through `set_value` is not a run: until their owners
  state the hold, the drawer's drag and the back swipe fit anew on every frame, and at a
  fractional ratio a box under the panel can change size by a pixel where `main` draws it
  antialiased.
- Bad, because until `ResolvedBorder` the sides of a border can differ by one device pixel at
  a fractional ratio.
- Bad, because every transform site and every caller of `PaintEffects::with_transform` breaks
  (allowed before 1.0).
- Bad, because a value listener of an animation is called when a run starts or ends with the
  value unchanged, and one that calls an application's callback has to compare first.
- Bad, because a reader an application leaves mounted over a disposed source keeps its last
  sample, and a view whose statement reads state of its own has to own a notifier for it: the
  scenario's table holds the views of the repository only.
- Bad, because a painter can no longer place a settled axis-aligned edge between two pixels.
- Neutral, because hit testing uses the true matrix and paint a whole-pixel one, under half a
  pixel apart.

### Confirmation

The rows of "Targets" confirm the change their last column names. Beside them:

The animation change:

- `crates/flui-animation/tests/contracts/run_ownership.rs` has a test for each source that owns
  runs and each operation of `controller/commands.rs` that starts or ends one, and a test in
  which a disposal mid-run calls no listener.
- `a_resize_is_reported_for_each_advance_of_the_collapse` (scenario, *new*): `Dismissible`'s
  `on_resize` across the start and the end of its resize run.

The statement change:

- The compiler: `TransformLayer::new`, a bare-matrix `with_transform` and a bare-matrix
  `push_transform` do not exist.
- `const` assertions: the layer's size, and `FragmentOp`'s existing bound
  (`crates/flui-rendering/src/context/paint.rs:118-121`) with `PaintTransform` in place of
  `Matrix4`.
- `harness_animated_transform_states_its_motion` (harness row, *new*): moving while a
  controller runs, at rest after it completes, after `stop()`, after `set_value`, after a
  parent swap to a source at rest and after a run that ends on a value that is not finite; a
  disposal mid-run leaves the sample and marks nothing, and the next `attach` reads `at_rest`;
  a flip of the motion alone marks a composited-layer update and no paint; an end on the
  identity marks paint. `harness_animated_transform_tick_dirty_marking` keeps passing.
- `harness_a_moving_translation_owns_a_layer` (harness row, *new*): for `RenderTransform` and
  `RenderContainer`, the picture, `paint_effects` and the updates agree for a translation at rest
  and moving, and the motion alone marks a paint at the crossing.
- `a_rebuilt_transform_comes_to_rest_with_its_run` reads each node's `paint_effects` through
  `Tester::frame` (the shared-axis page in `crates/flui-material/tests/`), and
  `a_source_disposed_mid_run_leaves_no_moving_layer` holds §2's three owners.

The grid change:

- The compiler: `GridRect` has no constructor outside `GpuStateStack`'s two functions, and the
  constructors of §4 take it or a `NotSnapped`; `Ctm`'s fields are private to its module, so
  `GpuStateStack` has no way to set the matrix apart from the grid; `is_translate_scale`,
  `snap_device_edges` and `snap_device_point` are gone.
- `a_grid_follows_the_rest_frame` (unit test beside `Ctm`, *new*): one row per cell of §3's
  table that has no `Carried` in it, and a save and a restore around a moving translation.
  `a_command_transform_under_a_moving_translation_leaves_the_grid_it_found` (engine readback,
  *new*) holds the command's transform, which only the dispatcher installs.
- `an_offscreen_target_snaps_to_the_root_grid` (engine readback, *new*): content under a group
  opacity at a fractional origin reads as the same content drawn directly.
- `a_moving_link_adds_a_pixel_to_every_footprint_below_it` (scene, *new*): a content inside the
  layer's boundary, a placed child and a slotted child boundary.
- `placed_glyphs_move_with_whole_pixels` (`crates/flui-painting/tests/parley_oracle.rs:685`),
  `a_surface_side_is_snapped_to_whole_device_pixels` and
  `a_hard_rect_clip_keeps_the_pixels_whose_centres_are_inside`
  (`crates/flui-engine/src/record/state_stack.rs`) keep passing unchanged.

The later changes:

- Scroll: `harness_viewport_lays_out_at_a_whole_device_pixel_of_its_offset` (harness row,
  *new*: the three viewports, a position at the content's end, content that grew at the old end,
  and the position, which stays exact) and
  `harness_a_ratio_change_lays_out_the_nodes_that_read_it` (harness row, *new*: a read in
  layout, in dry layout and in an intrinsic, each followed by a change of ratio).
- `Carried`: the rows of `a_grid_follows_the_rest_frame` and of
  `a_moving_link_adds_a_pixel_to_every_footprint_below_it` for a moving scale and rotation,
  and `a_scale_that_ends_on_the_identity_moves_no_edge` (facade readback in
  `composited_layer_update_readback`, *new*).
- Widths: an authored `Border` has no `paint`, by the compiler, and
  `a_border_with_unequal_sides_paints_whole_bands` (batcher, *new*).
- §8: `harness_a_boundary_three_levels_down_reads_the_edge_of_its_slot` (harness row, *new*).
- Held gestures: `a_dragged_panel_is_moving_while_the_finger_is_down` (scenario, *new*), for
  the drawer and the back swipe.

## Pros and cons of the options

### 1. Stated motion, rest frame, whole-pixel carriage (chosen)

- Good, because all three kinds of frame are sharp and keep sizes, the damage rule is
  unchanged but for a one-pixel kernel, and a moving chunk's recording replays.
- Good, because the statement comes from `Animation::is_animating()`, which the transitions and
  the drag already answer.
- Bad, for the steps, the pixel at an end and the motion it does not see, as "Consequences"
  has them, and because an author who animates by rebuilding has to know `Transform::motion`.

### 2. Stated motion, fractional offset drawn directly

The option closest to the chosen one, and ADR-0098 §6's wording.

- Good, because motion is continuous at any speed.
- Bad, because abutting fills under the scope blend with what is behind them on every frame of
  the motion: the blend measured above. Flutter records a gap between two decorated slivers
  while they scroll ([flutter#166822](https://github.com/flutter/flutter/issues/166822)),
  where antialiasing of the shared edge is the suspected cause.
- Bad, because a hard clip inside the scope cannot be a scissor at a fractional offset, and
  glyphs need a sampled quad or a vertical subpixel bin: three new raster paths.
- Bad, because the fraction changes each frame and every chunk under the scope is recorded
  again.

### 3. A texture per moving scope

Chromium's compositor and WebRender's surfaces work this way; `will-change: transform` asks for
it ahead of the animation.

- Good, because motion is continuous with no seam inside the scope.
- Bad, because each moving scope costs a target the size of its content and a pass, on every
  frame the content changes, against the target of no pass added.
- Bad, because the texture is rastered at one position and scale: Chromium records blurred
  content in a layer drawn at a fractional translation
  ([change 2175553002, bug 521364](https://codereview.chromium.org/2175553002)), and content
  that settles has to be rastered again at its rest position, a step option 1 has too.
- Neutral, because the last row of "What each change builds" takes the part of it that is free.

### 4. Inference in the rendering pipeline

- Good, because no source declares anything.
- Bad, because rest is seen only by a frame in which nothing changed, so a frame has to be
  scheduled N frames after the last change for no other reason.
- Bad, because one move (a layout change, a jump) reads as motion: it is drawn unsnapped for N
  frames and then pops.
- Bad, because scrolling changes the same transforms and has to be told apart by a statement
  anyway.
- Bad, because it adds a record per node, keyed by `RenderId`, that mirrors the animation's own
  state.

### 5. Inference in the engine

- Bad, for the reasons of option 4.
- Bad, because the raster side would hold state per scene node across versions that the owner
  cannot see or test headless.

### 6. Every scope's translation rounded, no statement

- Good, because nothing is declared and nothing is drawn between pixels.
- Bad, because content inside a settled scope and content beside it round separately, so an
  edge they share can open or overlap by a pixel for as long as the scope stands: the wobble
  bug 2004666 records for content snapped against its own cache's node.
- Bad, because a scope that scales still re-snaps each edge every frame.

### 7. A change of run ownership notifies the animation's `Listenable` (chosen)

- Good, because one channel tells a reader to read again, and a reader of the value is already
  on it: the render object needs one subscription and one ticket for the pair.
- Good, because every combinator in the repository relays that channel today, so two sources
  change and no relay is added: no allocation, no third channel on each proxy.
- Good, because a view that rebuilds per tick listens to a `Listenable` (`AnimatedBuilder`,
  the route's relay at `crates/flui-widgets/src/navigator/modal_route.rs:253-260`) and gets the
  rebuild that states `at_rest` with nothing to subscribe to.
- Bad, because the compiler does not hold it: a source that owns runs has to notify, and the
  contract test's table holds the sources of the repository only.
- Bad, because a value listener is called for a change it may not read, at most twice a run,
  and the tests that count notifications across a start or a `stop()` move by one.
- Bad, because disposal is outside it: a disposed source is silent (ADR-0177), and a reader
  that outlives its source keeps its last sample (§2).

### 8. A channel of its own on `Animation`

`fn listen_activity(&self, listener: ListenerCallback) -> Subscription`, required, as
`ScrollPosition` keeps its activity apart from its pixels (`scroll_position.rs:429-434`).

- Good, because a required method makes every implementor answer where its changes are told,
  and a value listener is never called for a change of ownership.
- Bad, because a required method can be answered with an inert subscription, as the drag
  answers its status today (`anchored_drag.rs:957-960`): the compiler holds a site, not the
  delivery, and the same contract test is needed.
- Bad, because `ProxyAnimation` and `AnimationSwitch`, whose parent changes, each need a third
  notifier and a third relay to it, allocated for every transition whether or not anything
  listens.
- Bad, because a view that rebuilds per tick listens to one `Listenable`: each author who states
  `Transform::motion` would have to merge a second one or leave the statement stale, which is
  the defect moved from the framework to its users.
- Bad, because the channel that exists, the status, cannot stand in for it: a status names a
  direction (ADR-0193), a write by `set_value` leaves a directional status with no run
  (`controller.rs:1313-1331`), and a run that starts in the status the last one left commits
  an equal status, which is silent (`:1220-1229`).

### 9. `Moving` for as long as the source is attached

`TransformTree::UpdateSnapping` snaps the screen translation of a node that asks for it and
whose transform to the screen is a scale or a translation, and skips one whose
`to_screen_is_potentially_animated` is set (`cc/trees/property_tree.cc`), a flag the animation
system holds for as long as an animation is attached. Chromium then draws that node from a
texture at its fractional offset; in this engine the flag would select §3's `Moving`.

- Good, because no flip has to be delivered: nothing can be stale.
- Good, because the end of a run moves no edge.
- Bad, because a settled scale under a transition (a pressed card at 0.97, a chip at 1.1) is
  never snapped: this engine would draw it blurred for as long as the widget is mounted.
- Bad, because a settled translation would keep §3's whole-pixel carriage for good, so an edge
  it shares with content outside the scope can stand a pixel open or overlapped (option 6's
  defect, for every sheet and drawer at rest).

## More information

What the other engines do, with what this record takes:

- **WebRender** snaps a primitive through a snapping transform that takes an animated property
  binding as the identity (`calculate_snapping_transform`, `spatial_tree.rs:1224-1265`; the
  assumption and its open question at `:1253-1255`), which is §3's rest frame. §5 and §6 weigh
  its border and scroll snapping.
- **Chromium** rounds the screen translation of a node unless the node or an ancestor may
  animate (`TransformTree::UpdateSnapping`, `cc/trees/property_tree.cc`): a statement from the
  animation system, weighed as option 9.
- **Flutter** takes a hint per picture, `willChangeHint`, that turns its raster cache off
  ([`SceneBuilder.addPicture`](https://api.flutter.dev/flutter/dart-ui/SceneBuilder/addPicture.html)),
  and snaps a cached layer's translation to whole pixels (`RasterCacheUtil::GetIntegralTransCTM`,
  `flow/raster_cache_util.h`). Its uneven borders at fractional ratios are
  [flutter#151065](https://github.com/flutter/flutter/issues/151065) and
  [#90926](https://github.com/flutter/flutter/issues/90926). The first proposes layout in
  physical pixels, which ADR-0098 declines; §5 makes the width whole and leaves the rest of
  layout logical.
- **GPUI** turned off rounding in its layout engine because it broke pixel-exact images at a
  ratio that is not a power of two (`zed-industries/zed@f738fbd4f8754ae83c720a5b3cb81e8dc3315ee5`,
  [zed#31836](https://git.secluded.site/zed/commit/f738fbd4f8754ae83c720a5b3cb81e8dc3315ee5)).
  Positions and sizes stay unrounded in layout here too; layout reads two things on the device
  grid, a width (§5) and a viewport's scroll offset (§6). ADR-0098 §6's "Firefox and GPUI do
  the same", about widths, is not a premise of this record.

Revisit the whole-pixel carriage when the last row of "What each change builds" is measured, or
when the owed run or an application reports stepped motion at a ratio of 1 that a texture
cannot take. Revisit the rest frame of a moving matrix when `Animation` exposes the value a run
will rest at. Revisit `TIE_REACH` if a host reports a ratio whose device coordinates fall
within 1/512 below a half by arithmetic and not by rounding error. Revisit option 8 if a value
listener is measured doing work on the notifications option 7 adds. Revisit silent disposal if
a framework owner is found that disposes a source under a reader it leaves mounted.
