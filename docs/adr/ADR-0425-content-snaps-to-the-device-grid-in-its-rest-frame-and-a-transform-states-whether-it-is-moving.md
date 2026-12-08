# ADR-0425: Content snaps to the device grid in its rest frame, and a transform states whether it is moving

- **Status:** Proposed (2026-12-08)
- **Date:** 2026-12-08
- **Related:** [ADR-0098](ADR-0098-owned-f64-geometry-values.md) (§6 decides the rounding rule,
  edges and covering bounds, where to snap and the width rule; this record gives them a Rust
  shape and changes the clauses "What changes in accepted records" quotes);
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (§4's
  kernel and §9's recording key, each changed in one clause);
  [ADR-0411](ADR-0411-a-paint-leaves-out-the-subtrees-its-clips-hide.md) (§3's edge at a
  content's root, changed by §8);
  [ADR-0193](ADR-0193-directional-phase-names.md) (`is_animating()` is run ownership; §2 makes
  its change a notification);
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

## Context and problem statement

ADR-0098 §6 is accepted and not built. Paths and lines are at `3d1e3fd`.

| Fact | Evidence |
|---|---|
| A rectangle or rounded-rectangle fill snaps only when its paint turns antialiasing off; an antialiased one is drawn at its fractional device position | `crates/flui-engine/src/record/batches/shapes.rs:137-171`, `:488-509` |
| A hard rectangle clip snaps its scissor; an antialiased or rounded clip is evaluated at its fractional edges, and every rectangle clip also enters the clip chain unsnapped | `crates/flui-engine/src/record/state_stack.rs:590-604`, `:158-175`; `crates/flui-engine/src/painter/transform_clip.rs:140-163` |
| A fill's corners are composed in `f64`, a clip's in `f32` | `state_stack.rs:373-376`, `:530-576` |
| Whether an edge snaps is asked of the matrix, at three sites | `is_translate_scale`, `state_stack.rs:485`; read at `shapes.rs:137`, `:455` and `state_stack.rs:592` |
| A command's transform is installed and taken back by overwriting the matrix, outside the save stack | `crates/flui-engine/src/layers/dispatcher.rs:152-208`; `state_stack.rs:334-336` |
| A paragraph's row is `round(baseline × scale)` plus the floor of its top; its columns are quarter-pixel bins | `crates/flui-painting/src/display_list/paragraph.rs:359-394` |
| Two fills that meet at 7.75 device pixels leave `[221, 0, 34]` in the shared row, `[215, 0, 40]` under hard clips and `[165, 0, 90]` under antialiased ones, where `[255, 0, 0]` is asked | `adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset`, `tests/sliver_clip_readback.rs:212`, ignored at `:238`; `docs/gaps.md`, "Adjacent slivers at a fractional scroll offset leave a seam" |
| Nothing below `flui-objects` says a transform is moving: a transform layer is a matrix, and so is the link the scene maps a footprint through | `crates/flui-layer/src/layer/transform.rs:46-58`; `crates/flui-layer/src/scene/geometry.rs:39`, `:689`; `crates/flui-rendering/src/traits/paint_effects.rs:104`; `crates/flui-rendering/src/context/paint.rs:109` |
| The slide, scale and rotation transitions and the anchored drag share one render object, which reports its matrix as a layer a tick patches in place, a pure translation included, and holds the animation that drives it | `crates/flui-objects/src/proxy/animated_transform.rs:13-27`, `:77-108`, `:569-577`; `crates/flui-widgets/src/transitions/transform_view.rs:31-41`; `crates/flui-widgets/src/scroll/anchored_drag.rs:1249` |
| `RenderTransform` splices a pure translation as a child offset and reports no layer for it; three functions each decide that fork | `crates/flui-objects/src/layout/transform.rs:186`, `:441-443`, `:465-470` |
| An animation answers whether a run or a gesture holds it, and that answer can change with no notification: a stopped controller notifies its status alone, a disposed source nothing, and the anchored drag only its position's activity listeners | `Animation::is_animating`, `crates/flui-animation/src/animation.rs:94-100`; `crates/flui-animation/src/controller/commands.rs:243-261`; `crates/flui-animation/src/controller.rs:985-1003`; `crates/flui-animation/src/switch.rs:498-505`; `anchored_drag.rs:934-964`; `crates/flui-rendering/src/view/scroll_position.rs:429-439`, `:935-948` |
| Every combinator relays its parent's value notifications, and what rebuilds per tick listens to a `Listenable` | `link_parent`, `animation.rs:277-291`; `crates/flui-animation/src/proxy.rs:133-176`; `crates/flui-widgets/src/transitions/animated_builder.rs:30-46` |
| Scrolling is layout: a viewport lays its slivers out from `ViewportLayout::pixels()` | `crates/flui-objects/src/sliver/viewport/viewport.rs:525`, `:547`; `crates/flui-rendering/src/view/viewport_offset.rs:122-124` |
| A chunk's recording is keyed by the fraction of its device translation, whose bits change when a fraction that is not dyadic crosses a power of two | `crates/flui-engine/src/record/cache/key.rs:44-60`; ADR-0304 §9 |
| `snap_device` is the extent rule of every host; `resolve_stroke_width` has no caller, and layout has no access to the ratio | `crates/flui-foundation/src/geometry/snap.rs:205-228`, `:237`; `rg -n device_pixel_ratio crates/flui-rendering/src/context` finds only `paint.rs` |
| No layout reads a border's width: `Container` does not fold it into its padding, and a border is painted as a ring or as four rectangles from the authored widths | `crates/flui-widgets/src/container.rs:61-66`; `crates/flui-painting/src/styling/box_decoration_paint.rs:736-795` |
| A node's stored bound and a boundary's paint take a scale above them as 1 or more | `an_ancestor_scale_below_1_still_loses_the_pixel_a_content_clip_shares`, `crates/flui-layer/tests/scene_damage.rs:2582`; `crates/flui-rendering/src/pipeline/owner/paint/reach.rs:25-47` |

Content that moves by a fraction of a pixel each frame and is snapped edge by edge changes size
by a device pixel from frame to frame. Content that is never snapped is blurred and leaves the
seam measured above. Which content snaps, in which space, through which one function, and how
does the engine learn that a transform is moving and that it has stopped?

## Decision drivers

- A settled edge parallel to an axis lies on a pixel boundary: no blur, and two fills that share
  an edge share it after snapping.
- A box keeps its device size while it moves.
- A source that does not say it moves degrades to sharp content, and a source that said so
  cannot leave it said after its run: no content stays unsnapped at rest.
- One rule for the pixels a frame draws and the damage it reports (ADR-0304 §4).
- The frame path is synchronous: no history kept per node, no frame scheduled only to notice that
  motion stopped, no allocation and no pass added per draw command.
- Rules are types: a pipeline cannot draw a rectangle that skipped the snapping function, a
  transform cannot be built or handed across a crate without stating its motion, and the grid
  cannot be changed apart from the matrix it belongs to.
- An application author who uses the framework's transitions writes nothing.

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
each change builds"). *new* marks a test that does not exist at `3d1e3fd`. The harnesses:

- **IR**: a test inside `flui-engine` (`crates/flui-engine/src/tests/`) that records a scene and
  reads rectangle instances, scissors and clip links from the recorded commands; no adapter.
- **engine readback**: the same directory with `HeadlessRenderer`, beside `damage_readback.rs`
  and `version_readback.rs`, in CI's readback filter with them.
- **facade readback**: `tests/` with `flui_rendering::testing::SceneHost` and
  `flui_engine::HeadlessRenderer` (`tests/sliver_clip_readback.rs:20-31`), a row of a table
  under `#[ignore = "needs a GPU adapter"]` that CI's readback filter runs.
- **harness row**: `crates/flui-objects/tests/render_object_harness.rs` on
  `flui_rendering::testing::RenderTester`, read through `RenderReads` and `FrameRun::draw_list()`.
- **scene**: `crates/flui-layer/tests/scene_damage.rs`.
- **contract**: a module of `crates/flui-animation/tests/contracts/`.
- **scenario**: `flui_testing::scenario::Tester` in `crates/flui-widgets/tests/`.
- **heap**: `flui_foundation::testing::heap::CountingAllocator` as the target's
  `#[global_allocator]`, in `crates/flui-engine/tests/warm_frame_allocations.rs`.

| Target | Bar | Held by | Change |
|---|---|---|---|
| Two fills or clips that share an edge off the grid | the shared row reads `[255, 0, 0]` within 2 on lavapipe in every row of the table (boxes, decorated slivers, hard clips, antialiased clips, rectangles and rounded rectangles) | `adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset`, facade readback; its table `sliver_clip_seam_readbacks` keeps only `needs a GPU adapter` as its reason to be ignored and joins the readback filters | first |
| Every row of §4's table | each device edge is whole at three fractional origins, at an origin 1/1024 below a half, at 40 000.25 device pixels, and at ratios 1, 1.25, 1.5 and 2; a scissor and the clip link beside it hold one rectangle | `every_axis_aligned_pipeline_lands_on_pixel_edges`, IR, *new* | first |
| One edge reached by two expressions | `scale × (a + b)` and `scale × a + scale × b` on either side of a half land on one boundary | `two_expressions_of_one_edge_fit_alike`, a unit test beside `fit` in `flui-engine`, *new* | first |
| A paragraph and a box at one coordinate | the paragraph's top row and the box's top edge are one device row at the same origins and ratios | `a_paragraph_top_and_a_rect_edge_share_a_row`, IR, *new* | first |
| A border of one logical pixel | each side covers one device row or column at ratios 1.25 and 1.5, at three fractional origins | `a_one_logical_pixel_border_is_one_device_pixel`, IR, *new* | first |
| A fill thinner than a device pixel under a scale of 0.5 | it keeps its coverage at four phases; it neither vanishes nor grows to a pixel | `a_fill_thinner_than_a_device_pixel_keeps_its_coverage`, engine readback, *new* | first |
| Boxes under a moving translation at ratios 1, 1.25 and 1.5 | every rectangle instance has the same device width and height at 16 offsets a third of a pixel apart | `a_moving_translation_keeps_every_device_size`, IR, *new*; `a_slide_keeps_every_device_size_between_frames`, facade readback over `RenderAnimatedTransform` and a controller ticked by hand, *new* | first |
| The same offsets, once the chunks are admitted | `chunks_recorded` is 0 in every later frame, across 4096 device pixels of travel | `a_moving_translation_replays_its_recordings`, engine readback, *new* | first |
| A frame that repaints one boundary under a moving translation | its pixels equal a full frame's | `a_damaged_frame_under_a_moving_scope_matches_a_full_one`, engine readback with `mismatches` (`damage_readback.rs:842`), *new* | first |
| The flip of a statement | a patch that changes only the motion is one damage, of the scope's footprint with its kernel | `a_motion_flip_damages_the_scope_once`, scene, *new* | first |
| A run's end reaches every reader | for each source and each operation that starts or ends a run, the answer a value listener read at its last notification equals `is_animating()` after the call | `no_change_of_run_ownership_is_silent`, contract, *new*; `a_released_drag_tells_its_listeners_it_rests`, scenario, *new* | first |
| The cost of the statement | a frame under a moving scope allocates what the same frame allocates at rest and runs the same passes; `size_of::<TransformLayer>() <= size_of::<Matrix4>() + 8` and `size_of::<Ctm>() <= size_of::<glam::DMat4>() + 56`, asserted in `const` | `a_frame_under_a_moving_scope_allocates_what_it_does_at_rest`, heap, *new*; the two `const` assertions; `a_steady_state_frame_allocates_nothing` (`crates/flui-animation/tests/tick_allocation.rs`) and the `slide_transition_tick` perf scenario (`crates/flui-widgets/tests/perf.rs`) keep their counts | first |
| Recording cost per command | the first-frame and update rows of the `raster_share` bench (`crates/flui-app`) within 2% of `main` | a run of the bench on the branch and on `main`, dated in the change | first |
| A list scrolled at a fractional speed at a ratio of 1.25 | each row keeps its device height over 16 frames, and the last row meets the viewport's end | `scrolled_rows_keep_their_device_heights`, facade readback, *new* | scroll |
| A clip's shared pixel under an ancestor scale of 0.5 | the cull keeps the node, a placement damages the pixel, and a boundary's paint keeps the child | `an_ancestor_scale_below_1_keeps_the_pixel_a_content_clip_shares`, scene (replaces the test that pins the miss), and `harness_a_boundary_under_a_scaled_ancestor_keeps_the_child_its_clip_edge_shares`, harness row, *new* | §8 |

### §1 The rounding rule, and a reach at the tie for content

ADR-0098 §6's rule stands: nearest boundary, ties toward +∞, edges and not sizes, covering
bounds outward. `snap`, `snap_device`, `device_extent` and `device_size` keep the exact tie: an
extent is one number a host reads from its system, no second expression reaches it, and
`a_surface_side_is_snapped_to_whole_device_pixels`
(`crates/flui-foundation/tests/geometry/window_metrics.rs:132`) holds it unchanged.

A content edge is reached by two expressions, and for it a coordinate within `TIE_REACH` below
a half counts as the half:

```rust
// flui-engine, crate-private, beside `Grid` (§3): the only code that reads the reach
/// How far below a half a content edge still rounds up: 1/512 of a device pixel.
const TIE_REACH: f64 = 1.0 / 512.0;
/// A device coordinate on its boundary: the nearest; from `TIE_REACH` below a half upward, the next one.
fn fit(x: f64) -> f64;   // x - floor(x) >= 0.5 - TIE_REACH

// flui_foundation::geometry
/// A device width as whole pixels: 1 for a width in (0, 1], the floor above; 1 for zero.
pub fn resolve_device_stroke_width(width: DeviceCoord) -> DeviceCoord;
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

All grid arithmetic is `f64` over the stack's `DMat4`. `device_aabb` (`state_stack.rs:530`),
which narrows to `f32` before a scissor is decided, and the two functions over it (`:497`,
`:574`) go with their callers. `snap_device_edges` and `snap_device_point` lose their last
callers (`shapes.rs:149`, `:491`; `state_stack.rs:593`) and are deleted. `resolve_stroke_width`
calls `resolve_device_stroke_width`, so there is one width rule.

The grid is the root target's. An offscreen target at a whole-pixel origin with one texel per
pixel has the same grid. A target at another density (a supersampled tile, a filter's reduced
input) snaps to the root's boundaries mapped into it, never to its own texels: content snapped
against the node of its own cache wobbles against the rest (the first defect bug 2004666
records).

### §2 A transform states its motion, and a run cannot end unheard

```rust
// flui-layer
/// Whether a transform is part of the frame its content snaps in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "ADR-0425 §2: the engine handles both and a third state would be a third snapping rule")]
pub enum Motion {
    /// The transform holds its value: content snaps to the device grid through it.
    AtRest,
    /// A run or a gesture holds the transform: content snaps as if it were the identity.
    Moving,
}
impl Motion { pub const fn when(moving: bool) -> Self; }

pub struct TransformLayer { transform: Matrix4, motion: Motion }
impl TransformLayer {
    pub const fn at_rest(transform: Matrix4) -> Self;
    pub const fn moving(transform: Matrix4) -> Self;
    pub const fn motion(&self) -> Motion;
}

// flui-rendering
pub struct PaintTransform { matrix: Matrix4, motion: Motion }
impl PaintTransform {
    pub const fn at_rest(matrix: Matrix4) -> Self;
    pub const fn moving(matrix: Matrix4) -> Self;
}
pub struct PaintEffects { /* opacity, clip */ pub transform: Option<PaintTransform> }
impl PaintEffects { pub fn with_transform(self, transform: PaintTransform) -> Self; }
impl PaintContext<'_, A> { pub fn with_transform(&mut self, transform: PaintTransform, f: impl FnOnce(&mut Self)); }
pub enum FragmentOp { /* … */ PushTransform(PaintTransform), /* … */ }
```

`TransformLayer::new` is removed, not deprecated, and no seam that carries a transform scope
takes a bare matrix: `LayerStateStack::push_transform`
(`crates/flui-engine/src/layers/state_stack.rs:79`) and `LayerBuilder::push_transform`
(`crates/flui-layer/src/compositor/builder.rs:109`) take a `&TransformLayer` and a
`TransformLayer`, and the scene's link holds the motion (§3). Each of the 60 sites that build a
transform layer, tests, benches and `packages/flui-hot-reload/examples/scene_render/effects.rs`
included, fails to compile until it states the motion; none can reach the engine through a
wrapper that fills one in. `identity`, `translation`, `rotation` and `scale` stay and are at
rest. `PartialEq` on the layer compares the motion with the matrix. `OffsetLayer` and a node's
`Placement` have no motion: they are at rest. The hit-test path
(`crates/flui-rendering/src/protocol/context_api.rs:72`) keeps its matrix: it draws nothing.

**Every driver of a transform, and what it states:**

| Driver | Carrier | Statement |
|---|---|---|
| `SlideTransition`, `ScaleTransition`, `RotationTransition` and what is built from them: `AnimatedSlide`, `AnimatedScale`, `AnimatedRotation`, `Animate`'s effects (`motion/animate.rs:520-528`), symbol effects (`icon/symbol_effect.rs:732-737`), the parallax page transition (`navigator/parallax_transition.rs:217-221`), Material's fade-forwards, zoom and fade-through pages and its drawer (`packages/flui-material/src/page_transitions.rs:266-302`, `:379`; `drawer.rs:953`); the anchored drag (`scroll/anchored_drag.rs:1249`) | `RenderAnimatedTransform` | `moving` while its source's `is_animating()` is true, `at_rest` otherwise, read with the value |
| Material's shared-axis page (`page_transitions.rs:335-347`), the reorderable lift (`crates/flui-widgets/src/reorderable/session.rs:684-700`), `InteractiveViewer` (`scroll/interactive_viewer/state.rs:474`) | a `Transform` rebuilt per tick | `Transform::motion(Motion::when(…))`, from the route's two animations, the lift animation, and a held gesture or the viewer's fling (`interactive_viewer/fling.rs:390`) |
| any other `Transform`, `Container`'s transform, `RotatedBox`, `FittedBox`, the caret's offset (`crates/flui-objects/src/text/paragraph.rs:268`, `editable.rs:429`), `RenderFlow` and any other caller of `PaintContext::with_transform` | `RenderTransform` or a transform scope | `at_rest` |
| the flexible space bar's title (`packages/flui-material/src/flexible_space_bar.rs:277`) | a `Transform` rebuilt as its bar collapses | `at_rest`: its scale follows a scroll offset, which is layout (§6) |
| the frame's ratio layer (`crates/flui-rendering/src/pipeline/owner/paint.rs:402-412`), a follower's resolved transform, a placement | a layer | `at_rest` |
| a hero's flight (a `Positioned`, `navigator/hero_flight.rs:14`), `AnimatedPositioned`, `AnimatedAlign`, `RenderFractionalTranslation`, `paint_child_at`, a canvas transform inside a painter | layout or a child offset: no scope | none: part of the rest frame |
| scrolling | layout | none: §6 |

**The sample holds the motion.** `RenderAnimatedTransform` reads `is_animating()` where it
reads the value, in `attach` and in its one listener, under the same ticket, and its sample
(`Versioned`, `animated_transform.rs:132`) is the pair. Its commit compares the pair
(`:356-361` compares the value alone today): a change of the motion alone on a layered sample
is a composited-layer update, as a change of the matrix is, and on the identity it marks
nothing, since there is no layer. Paint, `paint_effects` and hit testing read the cached pair:
no `is_animating()` of an application's animation runs inside a walk, and a panic in one is
contained where a panic in `value()` is. A paused run is still a run, so its transform stays
`moving`.

**One owner of the layer-or-offset fork.** `RenderTransform` gains the motion and one function
answers whether it carries its matrix as a layer:

```rust
// flui-objects
impl RenderTransform {
    /// States whether a run or a gesture is changing the matrix; `AtRest` when never called.
    pub fn set_motion(&mut self, motion: Motion) -> RenderUpdateImpact;
    /// A layer for every matrix that paints and is not the identity while moving, a pure
    /// translation included; at rest, for every matrix that is not a pure translation.
    fn owns_effect_layer(&self) -> bool;
}
// flui-widgets
impl Transform { pub fn motion(self, motion: Motion) -> Self; }
```

`paint` and `paint_effects` ask `owns_effect_layer` where each tests `as_translation` itself
today (`transform.rs:441-443`, `:465-470`), and `set_transform` and `set_motion` compare its
answer before and after: a layer on both sides is a composited-layer update, a crossing is a
paint. A moving translation therefore reaches the engine as a `moving` layer, and a rebuilt
`Transform` that says it moves is patched per tick where today each tick repaints its subtree.
This narrows a rule of `crates/flui-objects/ARCHITECTURE.md:598-601` ("`RenderTransform` paints
a pure translation as a plain child offset, with no layer, so a static `Transform.translate`
costs nothing") to a translation at rest.

**No change of run ownership is silent.** The cached motion is a copy of the source's answer,
so the source refreshes it on every operation that changes the answer:

```rust
// flui_animation
pub trait Animation<T>: Listenable + fmt::Debug {
    /// Whether the source owns an active run, including a paused run. A change of this answer
    /// notifies the animation's `Listenable`, as a change of `value()` does.
    fn is_animating(&self) -> bool;
    // …
}
```

Three owners of the answer change; every other animation relays its parent's value
notifications already (`link_parent`, `animation.rs:277-291`; `ProxyAnimation::set_parent`
notifies on every swap, `proxy.rs:133-176`; an `AnimationSwitch` notifies after a hop,
`switch.rs:370`):

- `AnimationController` compares `run.is_some()` with the answer it last delivered where every
  transition is committed (`enqueue_delivery`, `controller/delivery.rs:45`, beside the status
  comparison of `controller.rs:1220-1229`); a difference makes the transition's value
  notification due whatever the value did. `stop()` (`commands.rs:259`) and a settle at the
  call that displaced a run reach no value listener today.
- A disposal that takes a run (`prepare_dispose`, `controller.rs:985`; `dispose_switch`,
  `switch.rs:446`) calls each value listener it withdrew once, after the source is disposed and
  before the listener is retired. A listener that calls back gets `AnimationError::Disposed`;
  queued deliveries stay dropped.
- The drag's `DragOffset` (`anchored_drag.rs:918-964`) answers `listen` from a notifier of its
  own, which relays the position's pixels and its activity
  (`ScrollPosition::add_activity_listener`, `scroll_position.rs:756`), so a release with no
  later pixel write reaches its listeners.

A value listener re-reads what it listens to, so a notification that changed no value costs it
one read of an equal value; a run adds at most two. A view that rebuilds per tick and states
`Transform::motion` gets its last rebuild from the same notification, with nothing to
subscribe to. An application's `Animation` that owns runs of its own keeps this rule or leaves
its readers with the last answer it notified.

### §3 The engine holds the grid in one value with the transform

```rust
// flui-engine, crate-private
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
struct Ctm { draw: glam::DMat4, grid: Grid }
```

`GpuStateStack` holds one `Ctm` where it holds a matrix (`state_stack.rs:35`), and nothing
writes one half of it: `translate`, which is at rest, and `concat`, which takes a matrix with
its motion, derive both; a save keeps
the `Ctm` (`SavedState`, `:71`), and a command's transform, which is installed outside the save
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
never summed into the rest frame's offset: one function splits a `Ctm` into whole pixels and a
fraction for the recording key, the replay's pixel origin and a paragraph's placement
(`text.rs:97-98` splits the matrix today), and under `Direct` the fraction is
`rest.offset`'s alone, the same bits in every frame of the motion. Each box keeps its size,
shared edges stay shared, a hard clip moves as a scissor, glyphs keep their rows and bins, and
the chunk recordings replay through the whole-pixel splice ADR-0304 §9 already has. The source
cannot do this rounding: only after composing is the device scale known, an ancestor's zoom and
the ratio included (ADR-0306, drivers).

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
(`RenderAnimatedTransform::apply_paint_transform`, `animated_transform.rs:579`), so a moving
translation is painted within half a device pixel of where it is hit. A follower is resolved
from the true matrices (`crates/flui-layer/src/tree/follower.rs:93-178`) and is at rest: under
a moving leader its edges snap anew each frame, within one device pixel of where the leader is
drawn.

**Footprints.** A fitted edge of a rectangle is the floor or the ceiling of the coordinate it
came from, so a settled rectangle lies inside the outward-rounded footprint ADR-0304 §4
computes from the unsnapped bounds. Two things land further and each widens the kernel, in
device pixels, where the scene maps a scope out:

- A paragraph's row takes two roundings (§4) and can land one device pixel from its unsnapped
  place: a content that holds a paragraph has a kernel of at least one.
- A moving translation adds a rounding to everything below it. The link the scene maps through
  holds the motion, `Link::Matrix(&Matrix4, Motion)` (`geometry.rs:39`, built at `:689`), and
  the two functions that walk links, `Scope::through` (`:168`) and `map_out_spread` (`:392`),
  add one device pixel for each moving translation they cross. Every path that maps out reads
  the links: the cull, a placement's damage, and `entry_reach` (`:978`) of a child boundary
  that is repainted alone. Nothing is stored on the layer, so a flip leaves nothing stale; an
  ancestor's stored kernel grows by maximum and is recomputed by `Publish`, as ADR-0304 §4 has
  it.

A moving matrix that is not a translation adds half a pixel times its largest scale, rounded
up, once `Carried` is built; until then it is drawn at its true matrix and adds nothing.

**Recording key.** `RasterKey` (`key.rs:57-60`) gains the grid's variant, and under `Direct`
its bits are the rest frame's: `rest.scale` and the fraction of `rest.offset`. Two frames that
fit geometry differently never share a recording, and a carried translation changes no bit of
the key.

### §4 Every pipeline takes its rectangle through one function

```rust
// flui-engine, crate-private
/// A rectangle after the grid. `local` is the rectangle in local space whose image under the
/// drawing transform is the fitted one; `device` is that image under `Direct`.
struct Fitted { local: Rect<f64>, device: Option<Rect<f64>> }

impl GpuStateStack {
    /// Content: each edge to its boundary.
    fn fit_edges(&self, rect: Rect<f64>) -> Fitted;
    /// A ring or a stroke: the outer edges as content, each inner edge the outer one moved
    /// inward by that side's width resolved in device pixels. `None` when `inner` is not
    /// inside `outer` on every side.
    fn fit_band(&self, outer: Rect<f64>, inner: Rect<f64>) -> Option<(Fitted, Fitted)>;
    /// A bound: floor of the minimum, ceiling of the maximum.
    fn fit_cover(&self, rect: Rect<f64>) -> Fitted;
}
```

`Fitted` has no other constructor, and each draw fits its rectangle once, before it chooses a
route: every carrier of a rectangle below takes the `Fitted`, so no route is left to remember
the grid. The type holds that a rectangle went through the function;
`every_axis_aligned_pipeline_lands_on_pixel_edges` holds what comes out. `fit_edges` is four
multiply-adds and four floors, reads no history and allocates nothing. Under `Off`, and for a
non-finite rectangle, it returns its input, which the pipeline refuses or antialiases as today.
`is_translate_scale` (`state_stack.rs:485`) is deleted: its three readers ask whether
`Fitted::device` is there, so under a moving scale, whose matrix is a translation plus a
positive scale and whose grid is not `Direct`, nothing snaps in the moving frame. Three rules
hold on every row:

- **An axis thinner than one device pixel is not snapped.** Its two edges could round to one
  boundary and the fill would vanish at some phases and show at others. It keeps its coverage.
  A band is the exception: its width is at least a pixel by `resolve_device_stroke_width`.
- **`Paint::anti_alias` no longer decides snapping.** It selects the aliased instance flag as
  before. A snapped edge has coverage 0 or 1 with either setting.
- **A clip is one rectangle.** The clip link stores `Fitted::local`, so the mask the chain
  evaluates and the scissor beside it cut at the same edge.

| Pipeline | Carrier at `3d1e3fd` | What goes through the function | Not snapped |
|---|---|---|---|
| Rectangle fill | an instance (`shapes.rs:136-203`); for a blend other than `SrcOver`, four vertices to the supersampled tile or the tessellated batch (`:204-264`) | `fit_edges`; the instance and the vertices take its corners | |
| Rounded rectangle and rounded superellipse fill | an instance (`:300`, `:455-509`) | `fit_edges` on the bounds; radii as recorded, clamped to the fitted size | the corner curves |
| Ring of two concentric shapes (`DrawOp::DRRect`, how a uniform border is painted) | the tessellator (`draw_drrect`, `:991`) | `fit_band` on the two shapes' bounds; the tessellator takes the fitted shapes | corner curves; a ring whose inner shape leaves its outer one |
| Stroke of a rectangle, a rounded rectangle or a line parallel to an axis | the tessellator (`:266-290`) | `fit_band` on the stroke's ink, so the outer edge snaps and the width is whole: a centred stroke of odd width has its centre line on a half pixel and one of even width on a boundary | the shape of a join; a stroke of any other path; width 0 stays one device pixel under any transform |
| Gradient or other shader fill | the fill's carrier | `fit_edges` on the geometry; shader coordinates keep the unfitted local mapping, so stops do not move when the box snaps | |
| Image, image region, texture | a quad | `fit_edges` on the destination; the source maps onto the fitted destination, so an image at one texel per pixel is sampled at texel centres | |
| Nine-slice | quads | `fit_edges` on the destination; each interior edge is its outer edge moved by the slice size rounded to whole pixels | |
| Hard rectangle clip | a scissor (`state_stack.rs:590-604`) and a clip link (`transform_clip.rs:140-163`) | `fit_edges` for both | |
| Antialiased rectangle clip | a clip link | `fit_edges`; under `Direct` it is a scissor too, since its coverage is 0 or 1 | under `Carried`, antialiased |
| Rounded and superellipse clip | the analytic clip and a clip link | `fit_edges` on the shape's bounds; `fit_cover` for the scissor in front of it | corner curves |
| Path clip bounds, damage, layer, blur, backdrop and filter bounds, offscreen targets | a scissor or a target's rectangle | `fit_cover` | |
| Shadow or blur with a sigma above zero | its bounds | `fit_cover` | the blurred shape |
| Text | glyph quads placed by `placed_glyphs` (`paragraph.rs:359`) under `Direct`; under any other grid the affine placement a rotation takes today (`text.rs:82-131`) | the paragraph's top on the cross axis through `fit`, in `f64`, before anything narrows; then `round(baseline × scale)` per run. The floor of the top (`paragraph.rs:372`) becomes that fit, and the two terms stay apart, so a recording and its replay at another whole pixel place glyphs from the same bits | the main axis, which keeps its quarter-pixel bins |
| Oval, circle, arc, path, points, vertices, atlas | their instances and tessellations; `is_axis_aligned` (`state_stack.rs:381`) keeps choosing a circle's route (`shapes.rs:704`) | | all of it |

Decision 17 of `crates/flui-engine/ARCHITECTURE.md` ("hard edges snap, bounds cover") becomes
"content edges fit, bounds cover", with this table.

### §5 A width is whole device pixels where it is drawn, and where layout reads it

- **In the engine.** `fit_band` resolves each side's device width with
  `resolve_device_stroke_width`, under whatever scale is above. A border of one logical pixel is
  one device pixel at 1.25 and at 1.5, and a non-zero width never disappears.
- **In painting.** `flui-painting` resolves before it paints, so the four-rectangle path of a
  border with unequal sides (`box_decoration_paint.rs:757-795`) draws whole bands too:

  ```rust
  // flui_foundation::geometry
  /// A width that is a whole number of device pixels at the ratio it was resolved for, in logical pixels.
  pub struct StrokeWidth(f64);
  /// `width` resolved at `ratio` by `resolve_device_stroke_width`.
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
  reading the ratio is laid out once more than it needs at the next change of ratio. Layout has
  no other way to read the ratio.
- No render object folds a border's width into layout today (`container.rs:61-66`). The first
  that does (a border inset for `Container`, the extent of `Divider`) uses this route.
- Under a scale above the ratio layer the engine resolves the scaled width again, so a band is
  whole there too, and its inner edge can differ from a layout inset by under one device pixel.

### §6 A viewport lays out at a whole device pixel of its scroll offset

"Scroll offsets snap as translations" (ADR-0098 §6) has no transform to act on, because a
scroll offset is a layout input. The rule moves to the one place a viewport reads the offset it
lays out from:

```rust
// flui-objects, sliver/viewport/core.rs, private
impl<O: ViewportOffset, L> ViewportCore<O, L> {
    /// The proposal's position on the device grid of `ratio`, and never past an extent the
    /// position itself is within.
    fn layout_pixels(&self, proposal: &O::Layout, ratio: DevicePixelRatio) -> f64;
}
```

`RenderViewport` and `RenderShrinkWrappingViewport` read `ViewportLayout::pixels()` through it
alone (`viewport.rs:525`, `:547`, `:552`; `shrink_wrapping.rs:316`, `:341`, `:346`), so the
snap is the viewport's and not each implementor's: `ViewportOffset` and `ViewportLayout` keep
their signatures, and `FixedViewportLayout`, `ScrollPosition` and an application's offset
change nothing. The function answers
`ratio.from_device_px(snap_device(ratio.to_device_px(p)))`; when `p` lies within the extents
last applied to the proposal and the snapped value does not, it answers the extent, so the end
of the content is the one position laid out off the grid and the last row meets the viewport's
end with no strip past it. Corrections apply to the exact position, and
`ViewportOffset::pixels()`, the metrics and the physics keep it. The viewport reads the ratio
from its layout context (§5), so it is laid out again when the ratio changes. Slivers then move
by whole device pixels, every row keeps its device size, and a chunk that is not repainted
replays its recording. WebRender snaps scroll offsets to device pixels in the same place in its
pipeline, before they enter a transform (`snap_offset` and `set_scroll_offsets`,
`spatial_node.rs:231-276`). Under a scale above the ratio layer the step is not whole and rows
can differ by a pixel while they scroll.

### §7 When motion starts and ends

Each line follows `commit` (`animated_transform.rs:335-384`) and `RenderTransform`'s setters.

- **Start on the identity.** The sample leaves the identity, which adds the layer: the
  enclosing boundary paints once (`:365-366`), and the layer it gains is `moving`. No edge
  moves on that frame beyond the motion's own step, because the carry starts at zero.
- **Start from another settled value.** The layer becomes `moving`: a changed effect, which
  damages its old and new bounds (ADR-0304 §4). An edge can move by one device pixel, as at an
  end.
- **End off the identity.** The run's last notification carries `at_rest` (§2). One changed
  effect, one damage, and the chunks under the layer are recorded under the settled key.
  Under `RenderAnimatedTransform` no render object paints; a `RenderTransform` whose
  translation comes to rest gives its layer up, which is a paint of its boundary.
- **End on the identity.** The layer disappears (`:13-27`), which is a paint of the enclosing
  boundary, as a run that crosses the identity midway pays twice today.
- **How far an edge moves at an end.** Not at all on the identity: the last moving frames and
  the settled frame snap alike. Otherwise each edge of a translation lands on the boundary
  nearest its true position, at most one device pixel from where the last moving frame drew it;
  the scope's origin moves by at most half. Until `Carried` is built, a scale or rotation is
  unsnapped while it moves and its edges move by up to half a pixel when it starts and when it
  ends.
- **State.** The motion has one owner at each level: the sample of the render object, the
  layer value in the scene, the link a footprint maps through, the `Ctm` on the engine's stack.
  Each is rebuilt from the one above it in the frame that reads it, and nothing is kept from a
  previous frame.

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
      /// For a chain that scales by less than 1 anywhere: such a clip is kept whole.
      shrunk: Bounds,
  }
  ```

  The cull and the footprint of a placed or slotted node already map through the chain above
  the node and take its least scale there; they read `shrunk` when it is below 1. `shrunk` is
  the limit of the strip as the scale falls, so it is right at every scale below 1 and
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

This record is `Proposed` and supersedes nothing; the `Supersedes` and `Superseded-by` pairs
that name the clauses below are written when it is accepted. Every clause of the four records
that is not quoted here stands.

Changed:

| Record | Clause | What it becomes |
|---|---|---|
| ADR-0098 §6 | "It is computed so that the float just below one half rounds to 0." | Stands for `snap`, `snap_device` and the extents built on them. A content edge within 1/512 of a pixel below a half rounds up (§1) |
| ADR-0098 §6 | "Snapping happens in raster-target coordinates, after the ancestor transforms are composed, and only when the composed transform is a translation plus a positive axis-aligned scale." | The transform that decides is the rest frame: the composed one with every moving matrix left out (§3) |
| ADR-0098 §6 | "Under rotation, skew or perspective, content is antialiased and not snapped." | Stands for a rest frame that rotates, skews or projects. Under a moving rotation or scale, content is fitted in its rest frame and carried, antialiased (`Grid::Carried`) |
| ADR-0098 §6 | "A layer whose transform is animating composites at its fractional offset and is not re-snapped each frame." | It is not re-snapped each frame, which is the rest frame. A translation is carried in whole device pixels: the clause describes a compositor that holds the layer as a texture, and this engine draws a layer's content into its parent's target, where a fractional offset puts every pair of abutting fills under the scope at the blend measured above on every frame of the motion, with every glyph resampled |
| ADR-0098 §6 | "Text snaps each run's baseline origin once, on the cross axis only" | Two roundings: the paragraph's top fits as an edge and each run's baseline is whole rows below it, so a box and a paragraph at one coordinate share a row and a paragraph moved by whole pixels keeps its glyph keys (§4) |
| ADR-0098 §6 | "Layout snaps one thing: border and stroke widths" | Two: a viewport also reads its scroll offset on the device grid (§6) |
| ADR-0098 §5 | "`pub fn snap_device_edges(rect: Rect<DeviceCoord>) -> Rect<DeviceCoord>;`" | Deleted with `snap_device_point`: content edges go through the engine's grid, and nothing else snapped a device rectangle (§1) |
| ADR-0304 §4 | "Its kernel is how far, in device pixels, the filters in the subtree spread past those bounds once mapped" | Also one device pixel for a content that holds a paragraph, and one for each moving translation on the chain a scope is mapped through, added where the chain is walked (§3) |
| ADR-0304 §9 | "`RasterKey` is the canonical bits (ADR-0098 §4) of the linear part of the chunk's device transform and of the fractional part of its translation; the integer part is applied at replay" | Under `Direct` the bits are the rest frame's, with the grid's variant; the carried whole pixels are applied at replay with the integer part (§3) |
| ADR-0411 §3 | "at a content's root it is a device pixel at the pipeline's pixel ratio" and "A scale the scene applies above the content is the one case the walk cannot see" | At a content's root it is the edge of the boundary's slot, from the factors the boundaries above it keep (§8) |

Made exact:

| Record | Clause | How |
|---|---|---|
| ADR-0098 §6 | "Scroll offsets snap as translations." | A scroll offset is a layout input and no translation holds it, so it snaps where the viewport reads it (§6) |
| ADR-0098 §6 | "Border and stroke widths are resolved to whole device pixels during layout" | For a width layout reads. A width that is only painted is resolved at paint by the same function, and the engine resolves every band again in device pixels (§5) |
| ADR-0098 §6 | "A ratio change invalidates layout" | It lays out the nodes that read the ratio (§5) |
| ADR-0193 | "Consumers inspect the value for position, `is_animating()` for ownership of a run (including a paused run)" | A change of that answer notifies the animation's `Listenable` (§2) |

### What each change builds

**The first change** builds the core: §1; §2 with the animation rule, the sample, the fork's
owner and the drivers' statements; §3 without `Grid::Carried`, with the link's motion and the
key; §4; the engine's half of §5; §7. Its tests are the rows of "Targets" marked *first* and
the first list of "Confirmation". It moves every readback that sampled an antialiased
axis-aligned edge and each test of `flui-animation` that counts value notifications across a
`stop()` or the start of a run, and states for each why the old expectation was the defect.
Until `Carried` exists a moving matrix that is not a translation makes the grid `Off`. The
animation rule of §2 names nothing of the engine and may merge ahead of the rest as a change of
`flui-animation` and the drag's adapter alone.

It rewrites, in the same change, the records that state what it replaces:
`crates/flui-engine/ARCHITECTURE.md:1190-1194` and `:1393-1401` (decision 17 and the open
item); `docs/gaps.md:1060-1065` (the seam's entry closes);
`crates/flui-native/platform-parity.toml:490-494` and `docs/platform-parity.md` from it;
the comment and the readback filter of `.github/workflows/ci.yml:846-852` and the filter of
`nightly-platforms.yml`; `crates/flui-painting/ARCHITECTURE.md:254-258` (how whole pixels reach
`placed_glyphs`); `crates/flui-objects/ARCHITECTURE.md:596-617` (the translation rule §2
narrows); `crates/flui-foundation/ARCHITECTURE.md:124-127` and
`crates/flui-foundation/README.md:152-156` (the functions that round);
`crates/flui-animation/docs/ARCHITECTURE.md:140-146` and `:199-202` (when value listeners are
notified); the module comment of `tests/sliver_clip_readback.rs`. The change that accepts this
record replaces the bullet of `docs/gaps.md:753` with one for each part below.

Left to changes of their own, each a bullet of `docs/gaps.md` once this record is accepted, in
this order:

| Part | Why it waits | Until then |
|---|---|---|
| §6 with the layout contexts' `device_pixel_ratio()` and its flag (§5) | It touches layout alone and the seam closes without it; the first change is already every carrier of §4 and every link of the scene | At a fractional ratio a row whose device height is not whole can differ by one device pixel between two frames of a fling or an animated scroll; at a whole ratio no size changes |
| `Grid::Carried` (§3) with its kernel and key | It needs glyph quads carried by an affine from their rest placement, and changes only the first and last frame of a scale or rotation | A moving scale or rotation is drawn unsnapped |
| `ResolvedBorder` in painting and the first layout readers of a width (§5) | No layout reads a width today, and the engine's band already makes a uniform border whole | A border with unequal sides is painted from its authored widths |
| §8 | It touches stored bounds and the paint walk only, and no pixel of the first change depends on it | The miss `an_ancestor_scale_below_1_still_loses_the_pixel_a_content_clip_shares` pins |
| Layout-driven moves (`AnimatedPositioned`, `AnimatedAlign`, a hero's flight) placing their child on the device grid, as §6 does for scrolling; a `RenderFlow` delegate stating the motion of a child's matrix | Each is a change of one widget | A box they move can differ by a pixel between frames at a fractional ratio |
| A follower composed from the carried offsets of its leader's chain | The resolver works below the common ancestor and does not know the device scale above it (`follower.rs:93-178`) | Under a moving leader a follower sits within one device pixel of it and re-snaps each frame |
| A moving scope that is already a texture (a group opacity, a filter) composited at its fractional offset with linear sampling | It restores sub-pixel motion where it costs no pass; it needs the offscreen path to accept a fractional origin and a readback that tells the two apart | It moves in whole pixels like any other scope |

### Consequences

- Good, because a settled frame has no antialiased axis-aligned edge and the seam row passes.
- Good, because a slide and a drag keep every box's size and replay their recordings; on
  `main` each fractional step records every chunk under the scope again.
- Good, because forgetting the statement costs at most one device pixel of size between two
  frames, and a statement cannot outlast its run: the run's end is a notification of the
  channel the statement was read on.
- Good, because a rebuilt `Transform` that states its motion is patched per tick where it is
  repainted today.
- Good, because no node keeps history and no frame is scheduled to detect rest.
- Bad, because a directly drawn translation moves in steps of one device pixel: at a ratio of 1
  a motion slower than one pixel a frame advances unevenly. Flutter's raster cache has the same
  property for the layers it holds as textures (`RasterCacheUtil::GetIntegralTransCTM`).
- Bad, because the end of a translation off the identity can move an edge by one device pixel,
  and motion that is no transform scope (a child painted at an offset, a layout-driven move) is
  not seen at all.
- Bad, because every transform site and every caller of `PaintEffects::with_transform` breaks
  (allowed before 1.0).
- Bad, because a value listener of an animation is called when a run starts or ends with the
  value unchanged, and a listener withdrawn by a disposal that took a run is called once more.
- Bad, because a painter can no longer place a settled axis-aligned edge between two pixels.
- Bad, because a scroll or a layout-driven move under a scale above the ratio layer is not on
  the grid and re-snaps each frame.
- Neutral, because hit testing uses the true matrix and paint a whole-pixel one, under half a
  pixel apart.

### Confirmation

The first change:

- The compiler: `TransformLayer::new`, a bare-matrix `with_transform` and a bare-matrix
  `push_transform` do not exist; `Fitted` has no constructor outside `GpuStateStack`'s three
  functions and the carriers take it; `GpuStateStack` has no function that sets the matrix
  apart from the grid; `is_translate_scale`, `snap_device_edges` and `snap_device_point` are
  gone.
- `const` assertions: the two sizes of the cost row, and `FragmentOp`'s existing bound
  (`crates/flui-rendering/src/context/paint.rs:118-121`) with `PaintTransform` in place of
  `Matrix4`.
- The rows of "Targets" marked *first*, by name.
- `a_grid_follows_the_rest_frame` (unit test beside `Grid` in `flui-engine`, *new*): one row
  per cell of §3's table that has no `Carried` in it, and a command transform installed and
  taken back under a moving translation leaves the `Ctm` it found.
- `an_offscreen_target_snaps_to_the_root_grid` (engine readback, *new*): content under a group
  opacity at a fractional origin reads as the same content drawn directly.
- `a_moving_link_adds_a_pixel_to_every_footprint_below_it` (scene, *new*): a content inside the
  layer's boundary, a placed child and a slotted child boundary.
- `harness_animated_transform_states_its_motion` (harness row, *new*): moving while a
  controller runs, at rest after it completes, after `stop()`, after `set_value`, after a
  parent swap to a source at rest and after a disposal mid-run; a flip of the motion alone
  marks a composited-layer update and no paint; an end on the identity marks paint.
  `harness_animated_transform_tick_dirty_marking` keeps passing.
- `harness_transform_owns_a_layer_for_a_moving_translation` (harness row, *new*): `paint`,
  `paint_effects` and both setters agree for a translation at rest and moving, and
  `set_motion` alone marks a paint at the crossing.
- `a_rebuilt_transform_comes_to_rest_with_its_run` (scenario, *new*; the lift and the viewer in
  `crates/flui-widgets/tests/`, the shared-axis page in `packages/flui-material/tests/`): each
  reports an `at_rest` transform in the frame after its run or gesture ends, read from the
  node's `paint_effects` through `Tester::frame`.
- `placed_glyphs_move_with_whole_pixels` (`crates/flui-painting/tests/parley_oracle.rs`) keeps
  passing, with a row where the top's fraction is within the reach below a half and the row is
  the next one.
- `a_surface_side_is_snapped_to_whole_device_pixels` and
  `a_hard_rect_clip_keeps_the_pixels_whose_centres_are_inside`
  (`crates/flui-engine/src/record/state_stack.rs`) keep passing unchanged.

The scroll change:

- `harness_a_viewport_lays_out_at_a_whole_device_pixel_of_its_offset` (harness row, *new*): both
  viewports, a position at the content's end, and an offset type of the harness whose
  `pixels()` does not snap.
- `harness_a_ratio_change_lays_out_the_nodes_that_read_it` (harness row, *new*): a read in layout, in
  dry layout and in an intrinsic, each followed by a change of ratio.
- `scrolled_rows_keep_their_device_heights`, as "Targets" has it.

The `Carried` change adds the rows of `a_grid_follows_the_rest_frame` and of
`a_moving_link_adds_a_pixel_to_every_footprint_below_it` for a moving scale and rotation, and
`a_scale_that_ends_on_the_identity_moves_no_edge` (facade readback, *new*). The border change:
an authored `Border` has no `paint`, by the compiler, and
`a_border_with_unequal_sides_paints_whole_bands` (IR, *new*). The §8 change: its row of
"Targets", and `harness_a_boundary_three_levels_down_reads_the_edge_of_its_slot` (harness row, *new*).

## Pros and cons of the options

### 1. Stated motion, rest frame, whole-pixel carriage (chosen)

- Good, because all three kinds of frame are sharp and keep sizes, and the damage rule is
  unchanged but for a one-pixel kernel.
- Good, because the fraction of a moving chunk's translation is the rest frame's, so its
  recording replays.
- Good, because the statement comes from `Animation::is_animating()`, which the transitions and
  the drag already answer.
- Bad, because slow motion at a low ratio advances in visible steps.
- Bad, because the end of a translation off the identity can move an edge by one device pixel.
- Bad, because motion inside a chunk (a child painted at an offset) and layout-driven motion
  are not scopes and are not seen.
- Bad, because an author who animates by rebuilding has to know `Transform::motion`.

### 2. Stated motion, fractional offset drawn directly

The option closest to the chosen one, and ADR-0098 §6's wording.

- Good, because motion is continuous at any speed.
- Bad, because abutting fills under the scope blend with what is behind them on every frame of
  the motion: the blend measured above, which Flutter records at rest as
  [flutter#166822](https://github.com/flutter/flutter/issues/166822).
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
  content under a fractional static translation such as `translate(-50%, -50%)` of an odd size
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
- Good, because every combinator in the repository relays that channel today, so three sources
  change and no relay is added: no allocation, no third channel on each proxy.
- Good, because a view that rebuilds per tick listens to a `Listenable` (`AnimatedBuilder`,
  the route's relay at `crates/flui-widgets/src/navigator/modal_route.rs:253-260`) and gets the
  rebuild that states `at_rest` with nothing to subscribe to.
- Bad, because the compiler does not hold it: a source that owns runs has to notify, and the
  contract test's table holds the sources of the repository only.
- Bad, because a value listener is called for a change it may not read, at most twice a run,
  and the tests that count notifications across a start or a `stop()` move by one.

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

### 9. `Moving` for as long as the source is attached

`TransformTree::UpdateSnapping` skips a node whose `to_screen_is_potentially_animated` is set
(`cc/trees/property_tree.cc`), a flag the animation system holds for as long as an animation is
attached.

- Good, because no flip has to be delivered: nothing can be stale.
- Good, because the end of a run moves no edge.
- Bad, because a settled scale under a transition (a pressed card at 0.97, a chip at 1.1) is
  never snapped: Chromium composites such content from a texture, and this engine would draw it
  blurred for as long as the widget is mounted.
- Bad, because a settled translation keeps its whole-pixel carriage for good, so an edge it
  shares with content outside the scope can stand a pixel open or overlapped (option 6's
  defect, for every sheet and drawer at rest).

## More information

What the other engines do, with what this record takes:

- **WebRender** snaps a primitive through a snapping transform that takes an animated property
  binding as the identity (`calculate_snapping_transform`, `spatial_tree.rs:1224-1265`; the
  assumption and its open question at `:1253-1255`), which is §3's rest frame.
- **Chromium** rounds the screen translation of a node unless the node or an ancestor may
  animate (`TransformTree::UpdateSnapping`, `cc/trees/property_tree.cc`): a statement from the
  animation system, weighed as option 9.
- **Flutter** takes a hint per picture, `willChangeHint`, that turns its raster cache off
  ([`SceneBuilder.addPicture`](https://api.flutter.dev/flutter/dart-ui/SceneBuilder/addPicture.html)),
  and snaps a cached layer's translation to whole pixels (`RasterCacheUtil::GetIntegralTransCTM`,
  `flow/raster_cache_util.h`). Its uneven borders at fractional ratios are
  [flutter#151065](https://github.com/flutter/flutter/issues/151065) and
  [#90926](https://github.com/flutter/flutter/issues/90926), which §5 answers.
- **GPUI** turned off rounding in its layout engine because it broke pixel-exact images at a
  ratio that is not a power of two (`zed-industries/zed@f738fbd4f8754ae83c720a5b3cb81e8dc3315ee5`,
  [zed#31836](https://git.secluded.site/zed/commit/f738fbd4f8754ae83c720a5b3cb81e8dc3315ee5)):
  layout stays unrounded here and the engine snaps after composing.

Revisit the whole-pixel carriage when the last row of "What each change builds" is measured, or
when an application reports stepped motion at a ratio of 1 that a texture cannot take.
Revisit the rest frame of a moving matrix when `Animation` exposes the value a run will rest
at. Revisit `TIE_REACH` if a host reports a ratio whose device coordinates fall within 1/512
below a half by arithmetic and not by rounding error. Revisit option 8 if a value listener is
measured doing work on the notifications option 7 adds.
