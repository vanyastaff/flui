# ADR-0425: Content snaps to the device grid in its rest frame, and a transform states whether it is moving

- **Status:** Proposed (2026-12-08)
- **Date:** 2026-12-08
- **Related:** [ADR-0098](ADR-0098-owned-f64-geometry-values.md) (§6 decides the rounding rule,
  edges and covering bounds, where to snap and the width rule; this record gives them a Rust
  shape and changes the two clauses "What changes in ADR-0098 §6" names);
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (§4's
  footprint and kernel, §9's recording key);
  [ADR-0306](ADR-0306-display-list-commands-hold-local-geometry-under-interned-transforms.md)
  (§2: the engine narrows once, after composing);
  [ADR-0411](ADR-0411-a-paint-leaves-out-the-subtrees-its-clips-hide.md) (§3: the device pixel
  a paint measures a clip by);
  [ADR-0415](ADR-0415-motion-rests-within-half-a-device-pixel.md) (§3: the presentation's one
  store of its ratio; §5: a fling ends within half a device pixel)
- **Sources:** read on 2026-12-08, cited inline: `servo/webrender` as published at
  `doc.servo.org/src/webrender/`; `chromium/src` branch `main`, `cc/trees/property_tree.cc`;
  `flutter/engine` `flow/raster_cache_util.h` at `HEAD` of the `flutter.googlesource.com` mirror

## Context and problem statement

ADR-0098 §6 is accepted and not built. Paths and lines are at `0361f5ed2`.

| Fact | Evidence |
|---|---|
| A rectangle or rounded-rectangle fill snaps only when its paint turns antialiasing off; an antialiased one is drawn at its fractional device position | `crates/flui-engine/src/record/batches/shapes.rs:137-171`, `:488-509` |
| A hard rectangle clip snaps its scissor; an antialiased or rounded clip is evaluated at its fractional edges | `crates/flui-engine/src/record/state_stack.rs:590-604`, `:622-640` |
| A fill's corners are composed in `f64`, a clip's in `f32` | `state_stack.rs:373-376`, `:530-576` |
| A paragraph's row is `round(baseline × scale)` plus the floor of its top; its columns are quarter-pixel bins | `crates/flui-painting/src/display_list/paragraph.rs:359-394` |
| Two fills that meet at 7.75 device pixels leave `[221, 0, 34]` in the shared row, `[215, 0, 40]` under hard clips and `[165, 0, 90]` under antialiased ones, where `[255, 0, 0]` is asked | `adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset`, `tests/sliver_clip_readback.rs:212`, ignored at `:238`; `docs/gaps.md`, "Adjacent slivers at a fractional scroll offset leave a seam" |
| Nothing below `flui-objects` says a transform is moving: a transform layer is a matrix | `crates/flui-layer/src/layer/transform.rs:46-58`; `crates/flui-rendering/src/traits/paint_effects.rs:104`; `crates/flui-rendering/src/context/paint.rs:109` |
| The slide, scale and rotation transitions and the anchored drag share one render object, which reports its matrix as a layer a tick patches in place, a pure translation included, and holds the animation that drives it | `crates/flui-objects/src/proxy/animated_transform.rs:13-27`, `:77-108`, `:569-577`; `crates/flui-widgets/src/transitions/transform_view.rs:31-41`; `crates/flui-widgets/src/scroll/anchored_drag.rs:1250` |
| An animation already answers whether a run or a gesture holds it | `Animation::is_animating`, `crates/flui-animation/src/animation.rs:94-100`; `anchored_drag.rs:962-964` |
| `RenderTransform` splices a pure translation as a child offset and `RenderFractionalTranslation` paints its child at an offset: both reach the engine as the translation of a chunk, with no layer | `crates/flui-objects/src/layout/transform.rs:442-443`; `crates/flui-objects/src/layout/fractional_translation.rs:209` |
| Scrolling is layout: a viewport lays its slivers out from `ViewportLayout::pixels()` | `crates/flui-objects/src/sliver/viewport/viewport.rs:525`, `:547`; `crates/flui-rendering/src/view/viewport_offset.rs:122-124` |
| A chunk's recording is keyed by the fraction of its device translation, so a chunk that moves by a fraction of a pixel is recorded again | `crates/flui-engine/src/record/cache/key.rs:51-60`; ADR-0304 §9 |
| `resolve_stroke_width` has no caller, and layout has no access to the ratio | `crates/flui-foundation/src/geometry/snap.rs:237`; `rg -n device_pixel_ratio crates/flui-rendering/src/context` finds only `paint.rs` |
| No layout reads a border's width: `Container` does not fold it into its padding, and a border is painted as a ring or as four rectangles from the authored widths | `crates/flui-widgets/src/container.rs:61-66`; `crates/flui-painting/src/styling/box_decoration_paint.rs:736-795` |
| A node's stored bound and a boundary's paint take a scale above them as 1 or more | `an_ancestor_scale_below_1_still_loses_the_pixel_a_content_clip_shares`, `crates/flui-layer/tests/scene_damage.rs:2582`; `crates/flui-rendering/src/pipeline/owner/paint/reach.rs:25-47` |

Content that moves by a fraction of a pixel each frame and is snapped edge by edge changes size
by a device pixel from frame to frame. Content that is never snapped is blurred and leaves the
seam measured above. Which content snaps, in which space, through which one function, and how
does the engine learn that a transform is moving?

## Decision drivers

- A settled edge parallel to an axis lies on a pixel boundary: no blur, and two fills that share
  an edge share it after snapping.
- A box keeps its device size while it moves.
- A source that does not say it moves degrades to sharp content, not to blurred content or a
  frame that fails.
- One rule for the pixels a frame draws and the damage it reports (ADR-0304 §4).
- The frame path is synchronous: no history kept per node, no frame scheduled only to notice that
  motion stopped, no allocation and no pass added per draw command.
- Rules are types: a pipeline cannot draw a rectangle that skipped the snapping function, and a
  transform cannot be built without stating its motion.
- An application author who uses the framework's transitions writes nothing.

## Considered options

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

## Decision

Chosen option: 1, because it is the only one in which a settled frame, a moving frame and the
frame between them are each sharp, keep every box's size and share edges, with no history, no
texture and no pass. The statement costs one byte on a layer and is read from the animation the
render object already holds.

### Targets

Each row is held by a test or an assertion. Those marked *new* are written by the change that
builds the section; the others exist.

| Target | Bar | Held by |
|---|---|---|
| Two fills or clips that share an edge off the grid | the shared row reads `[255, 0, 0]` within 2 on lavapipe in every row of the table (boxes, decorated slivers, hard clips, antialiased clips, rectangles and rounded rectangles) | `adjacent_clipped_slivers_leave_no_seam_at_a_fractional_offset` in `sliver_clip_seam_readbacks` (`tests/sliver_clip_readback.rs`), no longer ignored |
| Every pipeline of §4 | the device edges of each row are whole at three fractional origins and at ratios 1, 1.25, 1.5 and 2 | `every_axis_aligned_pipeline_lands_on_pixel_edges`, `flui-engine`, *new* |
| A border of one logical pixel | each side covers one device row or column at ratios 1.25 and 1.5, at three fractional origins | `a_one_logical_pixel_border_is_one_device_pixel`, `flui-engine`, *new* |
| A box under a running `SlideTransition` at a ratio of 1.25 | its device width and height are the same in every frame of the run | `a_slide_keeps_every_device_size_between_frames`, `tests/`, *new* |
| The same run, once its chunks are admitted | `chunks_recorded` is 0 in every frame; each chunk replays | `a_moving_translation_replays_its_recordings`, `flui-engine`, *new* |
| The end of a run | one damage for the scope; no edge moves by more than one device pixel, and none moves when the run ends on the identity | `a_scope_that_comes_to_rest_is_damaged_once`, `flui-layer`, and `a_slide_that_ends_on_the_identity_moves_no_edge`, `tests/`, *new* |
| The cost of the statement | a frame under a moving scope allocates what the same frame allocates at rest and runs the same passes; `size_of::<TransformLayer>() <= size_of::<Matrix4>() + 8` and `size_of::<Grid>() <= 48`, asserted in `const` | `a_frame_under_a_moving_scope_allocates_what_it_does_at_rest`, `flui-engine`, *new*; the two `const` assertions |
| Recording cost per command | the first-frame and update rows of the `raster_share` bench within 2% of `main` | the `raster_share` bench, run on the branch and on `main` |
| One edge reached by two expressions | values that differ by less than 1/512 of a pixel on either side of a half snap to one boundary | `two expressions of one edge snap alike`, a row of `snap_contract` (`crates/flui-foundation/src/geometry/snap.rs`), *new* |
| A fill thinner than a device pixel under a scale of 0.5 | it keeps its coverage at four phases; it neither vanishes nor grows to a pixel | `a_fill_thinner_than_a_device_pixel_keeps_its_coverage`, `flui-engine`, *new* |
| A list scrolled at a fractional speed at a ratio of 1.25 | each row keeps its device height over 16 frames | `scrolled_rows_keep_their_device_heights`, `tests/`, *new* |
| A clip's shared pixel under an ancestor scale of 0.5 | the cull keeps the node, a placement damages the pixel, and a boundary's paint keeps the child | `an_ancestor_scale_below_1_keeps_the_pixel_a_content_clip_shares` (replaces the test that pins the miss) and `a_boundary_under_a_scaled_ancestor_keeps_the_child_its_clip_edge_shares`, *new* |

### §1 The rounding rule has a reach at the tie

ADR-0098 §6's rule stands: nearest boundary, ties toward +∞, edges and not sizes, covering
bounds outward. One clause changes. A device coordinate within `TIE_REACH` below a half counts
as the half:

```rust
// flui_foundation::geometry
/// How far below a half a device coordinate still rounds up: 1/512 of a pixel.
pub const TIE_REACH: f64 = 1.0 / 512.0;

/// `x` on the nearest pixel boundary; from `TIE_REACH` below a half upward, the next one.
pub fn snap_device(x: DeviceCoord) -> DeviceCoord;   // x - floor(x) >= 0.5 - TIE_REACH

/// A device width as whole pixels: 1 for a width in (0, 1], the floor above; 1 for zero.
pub fn resolve_device_stroke_width(width: DeviceCoord) -> DeviceCoord;
```

Two fills share an edge only if both snap the same number, and the two are computed along
different chains: one as `scale × extent + translation`, the other as the translation of the
next chunk. In `f64` the two can differ in their last bit. At a ratio of 1.5 every odd logical
coordinate is a half in device pixels, so a tie is the common case there, and a tie decided by a
last bit puts the two edges a pixel apart. WebRender fixed that defect by quantizing origins to
1/128 of a pixel
([bug 2004666](https://bugzilla.mozilla.org/show_bug.cgi?id=2004666)). The reach moves the
unstable point from the half, which layout produces, to `0.5 - 1/512`, which it does not. All
grid arithmetic is `f64` over the stack's `DMat4`; the `f32` corners of `device_aabb`
(`state_stack.rs:530`) no longer decide a snapped edge, since an `f32` near 16 384 steps by the
reach itself. `resolve_stroke_width` calls `resolve_device_stroke_width`, so the two cannot
disagree. `snap`, `snap_edges` and `cover` for logical rectangles are unchanged.

The grid is the root target's. An offscreen target at a whole-pixel origin with one texel per
pixel has the same grid. A target at another density (a supersampled tile, a filter's reduced
input) snaps to the root's boundaries mapped into it, never to its own texels: content snapped
against the node of its own cache wobbles against the rest (the first fix of the same bug).

### §2 A transform states its motion

```rust
// flui-layer
/// Whether a transform is part of the frame its content snaps in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "ADR-0425 §2: the engine handles both and a third state would be a third snapping rule")]
pub enum Motion {
    /// The transform holds its value: content snaps to the device grid through it.
    AtRest,
    /// A run or a gesture is changing the transform: content snaps as if it were the identity.
    Moving,
}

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

`TransformLayer::new` is removed, not deprecated, and `with_transform` takes no bare matrix, so
every site that builds a transform scope fails to compile until it states the motion.
`identity`, `translation`, `rotation` and `scale` stay and are at rest. `PartialEq` on the layer
compares the motion with the matrix. `OffsetLayer` and a node's `Placement` have no motion: they
are at rest.

Who states what:

| Source | Statement |
|---|---|
| `RenderAnimatedTransform`: `SlideTransition`, `ScaleTransition`, `RotationTransition`, the anchored drag, and the page and hero transitions built from them | `moving` while its source's `Animation::is_animating()` is true, `at_rest` otherwise |
| `RenderTransform` (`Transform`) | `at_rest`; `Transform::motion(Motion)` and `RenderTransform::set_motion` are for an author who drives the matrix by rebuilding |
| `RenderFlow` and any other caller of `PaintContext::with_transform` | `at_rest` |
| the frame's ratio layer (`crates/flui-rendering/src/pipeline/owner/paint.rs:402-412`), a follower's resolved transform, a placement | `at_rest` |
| `paint_child_at`, `RenderFractionalTranslation`, a canvas transform inside a painter | no scope: part of the rest frame |
| scrolling | no transform: §6 |

`RenderAnimatedTransform` reads `is_animating()` where it reads the value: in `attach` and in
its listener, under the same ticket, and caches the pair. It also observes the status
(`Animation::listen_status`), so a run that ends without a new value still delivers a sample
whose motion is `AtRest`. Paint, `paint_effects` and hit testing read the cached pair: no
`is_animating()` of an application's animation runs inside a walk, and a panic in one is
contained where a panic in `value()` is. The change of motion alone is a composited-layer
update, as a change of the matrix is.

An application author writes nothing for the transitions above. A matrix driven by rebuilding a
`Transform` each frame is at rest in each frame: its content is sharp, and at a fractional
ratio a box under it can differ by one device pixel between two frames. That is the degraded
form the third driver allows, and `Transform::motion` removes it.

### §3 The engine keeps the rest frame beside the transform

`GpuStateStack` holds, beside the transform it draws with, where the device grid lies in the
current local space:

```rust
// flui-engine, crate-private
/// Scale and offset of a transform that is a translation plus a positive axis-aligned scale.
struct ScaleOffset { scale: [f64; 2], offset: [f64; 2] }

#[derive(Clone, Copy)]
enum Grid {
    /// The transform is `ScaleOffset` and nothing above carries: a local edge maps onto a device edge.
    Direct(ScaleOffset),
    /// A moving matrix above scales, rotates or skews. Edges snap through the rest frame, the
    /// transform with every such matrix left out, and the full transform carries them.
    Carried(ScaleOffset),
    /// The rest frame rotates, skews, reflects or projects: no pixel edge lines up.
    Off,
}
```

The grid is derived when a transform is pushed and saved with the state, 40 bytes:

| Pushed | Under `Direct(r)` | Under `Carried(r)` | Under `Off` |
|---|---|---|---|
| at rest, a translation plus a positive axis-aligned scale (a placement, a chunk's origin, a command's own transform, the ratio layer) | `Direct(r ∘ m)` | `Carried(r ∘ m)` | `Off` |
| at rest, any other matrix | `Off` | `Off` | `Off` |
| moving, a pure translation `t` | `Direct`, offset plus `snap_device(r.scale × t)` on each axis; the drawing transform takes the same whole pixels | `Carried`, likewise in the rest frame | `Off`; the matrix as it is |
| moving, any other finite matrix | `Carried(r)` | `Carried(r)` | `Off` |

A moving translation therefore reaches the target in whole device pixels: the whole pixels are
added to the translation column in device space, which is exact, so the fraction of the device
translation is the rest frame's and does not change while the scope moves. Each box keeps its
size, shared edges stay shared, a hard clip moves as a scissor, glyphs keep their rows and bins,
and the chunk recordings replay through the whole-pixel splice ADR-0304 §9 already has. The
source cannot do this rounding: only after composing is the device scale known, an ancestor's
zoom and the ratio included (ADR-0306, drivers).

A moving matrix that scales or rotates carries content that was snapped in the rest frame: at
the identity the frame equals the settled one, so a scale or rotation that starts or ends there
moves no edge. Under `Carried` nothing is on the target's grid, and edges are antialiased as
under a rotation (ADR-0098 §6, "Where to snap"). A non-finite matrix makes the grid `Off` and is
refused where it is today.

Hit testing and semantics keep the true matrix
(`RenderAnimatedTransform::apply_paint_transform`), so a moving translation is painted within
half a device pixel of where it is hit.

**Footprints.** A snapped coordinate is the floor or the ceiling of the coordinate it came from,
so settled content lies inside the outward-rounded footprint ADR-0304 §4 computes from the
unsnapped bounds, and that rule is unchanged. A moving translation adds a second rounding, so an
edge can land one pixel past it: a `Moving` transform layer gives the subtree below it a kernel
of one device pixel, in ADR-0304 §4's sense. A moving matrix that is not a translation adds half
a pixel times its largest scale, rounded up.

**Recording key.** `RasterKey` (`key.rs:57-60`) gains the grid: its variant and, under
`Carried`, the canonical bits of the rest frame's scale and of the fraction of its offset. Two
frames that fit geometry differently never share a recording.

### §4 Every pipeline takes its rectangle through one function

```rust
// flui-engine, crate-private
/// A rectangle after the grid: what a pipeline draws.
struct Fitted { local: Rect<f64>, device: Option<Rect<DeviceCoord>> }   // `device` under `Direct`

impl GpuStateStack {
    /// Content: each edge to its boundary.
    fn fit_edges(&self, rect: Rect<f64>) -> Fitted;
    /// A ring or a stroke: the outer edges as content, each inner edge the outer one moved
    /// inward by that side's width resolved in device pixels.
    fn fit_band(&self, outer: Rect<f64>, widths: EdgeInsets) -> (Fitted, Fitted);
    /// A bound: floor of the minimum, ceiling of the maximum.
    fn fit_cover(&self, rect: Rect<f64>) -> Fitted;
}
```

`Fitted` has no other constructor, and the instance builders (`RectInstance::rect` and its
siblings, the image and gradient quads, the scissor) take a `Fitted`, so a rectangle that
skipped the grid does not compile into a batch. `fit_edges` is four multiply-adds and four
floors, reads no history and allocates nothing. Under `Off`, and for a non-finite rectangle, it
returns its input, which the pipeline refuses or antialiases as today. Two rules hold on every
row below:

- **An axis thinner than one device pixel is not snapped.** Its two edges could round to one
  boundary and the fill would vanish at some phases and show at others. It keeps its coverage.
  A band is the exception: its width is at least a pixel by `resolve_device_stroke_width`.
- **`Paint::anti_alias` no longer decides snapping.** It selects the aliased instance flag as
  before. A snapped edge has coverage 0 or 1 with either setting.

| Pipeline | What goes through the function | Not snapped |
|---|---|---|
| Rectangle fill | `fit_edges` | |
| Rounded rectangle and rounded superellipse fill | `fit_edges` on the bounds; radii as recorded, clamped to the fitted size | the corner curves |
| Ring of two concentric shapes (`DrawOp::DRRect`, how a uniform border is painted) | `fit_band` | corner curves |
| Stroke of a rectangle, a rounded rectangle or a line parallel to an axis | `fit_band` on the stroke's ink, so the outer edge snaps and the width is whole: a centred stroke of odd width has its centre line on a half pixel and one of even width on a boundary | a stroke of any other path; width 0 stays one device pixel under any transform |
| Gradient or other shader fill | `fit_edges` on the geometry; shader coordinates keep the unfitted local mapping, so stops do not move when the box snaps | |
| Image, image region, texture | `fit_edges` on the destination; the source maps onto the fitted destination, so an image at one texel per pixel is sampled at texel centres | |
| Nine-slice | `fit_edges` on the destination; each interior edge is its outer edge moved by the slice size rounded to whole pixels | |
| Hard rectangle clip | `fit_edges`, then the scissor (today's rule) | |
| Antialiased rectangle clip | `fit_edges`; under `Direct` it is a scissor, since its coverage is 0 or 1 | under `Carried`, antialiased |
| Rounded and superellipse clip | `fit_edges` on the shape's bounds; `fit_cover` for the scissor in front of it | corner curves |
| Path clip bounds, damage, layer, blur, backdrop and filter bounds, offscreen targets | `fit_cover` | |
| Shadow or blur with a sigma above zero | `fit_cover` on its bounds | the blurred shape |
| Text | the paragraph's top on the cross axis through `snap_device`, then `round(baseline × scale)` per run: the floor at `paragraph.rs:387` becomes the snap, and the two terms stay apart so a recording and its replay at another whole pixel place glyphs from the same bits, so text and a box drawn at one coordinate land on one row; columns keep their quarter-pixel bins | the main axis |
| Oval, circle, arc, path, points, vertices, atlas | | all of it |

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
  impl DevicePixelRatio { pub fn stroke_width(self, authored: f64) -> StrokeWidth; }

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
  for layout when the ratio changes. Layout has no other way to read the ratio, so a reader
  cannot miss the invalidation.
- No render object folds a border's width into layout today (`container.rs:61-66`). The first
  that does (a border inset for `Container`, the extent of `Divider`) uses this route.
- Under a scale above the ratio layer the engine resolves the scaled width again, so a band is
  whole there too, and its inner edge can differ from a layout inset by under one device pixel.

### §6 A viewport lays out at a whole device pixel of its scroll offset

"Scroll offsets snap as translations" (ADR-0098 §6) has no transform to act on, because a
scroll offset is a layout input. The rule moves to the layout seam:

```rust
// flui_rendering::view
pub trait ViewportOffset {
    /// Starts a layout proposal whose `pixels()` is the accepted position on the device grid of `ratio`.
    fn begin_layout(&self, ratio: DevicePixelRatio) -> Self::Layout;
    // …
}
```

`ViewportLayout::pixels()` answers `ratio.from_device_px(snap_device(ratio.to_device_px(p)))`;
corrections apply to the exact position, and `ViewportOffset::pixels()`, the metrics and the
physics keep it. A viewport cannot start a layout without the ratio, which it reads from its
layout context (§5), so it is laid out again when the ratio changes. Slivers then move by whole
device pixels, every row keeps its device size, and a chunk that is not repainted replays its
recording. WebRender snaps scroll offsets to device pixels in the same place in its pipeline,
before they enter a transform (`spatial_node.rs:225-241`, `:262-267`,
[source](https://doc.servo.org/src/webrender/spatial_node.rs.html)). Under a scale above the
ratio layer the step is not whole and rows can differ by a pixel while they scroll.

### §7 When motion starts and ends

- **Start.** The layer becomes `moving`: a changed effect, which damages its old and new bounds
  (ADR-0304 §4). A run that starts on the identity moves no edge on that frame, because its
  device offset starts at zero; one that starts from another settled value can move an edge by
  one device pixel, as at its end.
- **End.** The layer becomes `at_rest`, or disappears on the identity
  (`animated_transform.rs:13-27`). One changed effect, one damage, and the chunks under it are
  recorded once under the new key. No render object paints.
- **How far an edge moves at the end.** Not at all when the scope ends on the identity. Otherwise
  each edge lands on the boundary nearest its true position, at most one device pixel from where
  the last moving frame drew it; the scope's origin moves by at most half.
- **A flip that never arrives.** A source whose `is_animating()` turns false without a value or
  status notification leaves its scope moving. The content stays sharp and whole-pixel placed;
  its edges can sit one pixel from where the rest frame would put them until the next
  notification. No frame is scheduled to look for it.
- **State.** The motion has one owner at each level: the sample cell of the render object, the
  layer value in the scene, the grid on the engine's stack. Nothing is kept from a previous
  frame.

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
- **Paint.** A boundary's paint starts from the `Edge` (`reach.rs:37`) of its slot: the edge the
  parent's walk holds where it places the boundary, kept on the boundary's paint record. Under
  an ancestor's effect transform that edge is `Edge::UNMEASURED`, as it is inside one content.
  A walk that places a clean boundary under a wider edge than its last paint used, when that
  paint left a child out by the clip measure, paints the boundary in the same pass. A boundary
  painted alone reads the kept edge where it reads `Edge::at(ratio)` today (`crates/flui-rendering/src/pipeline/owner/paint.rs:1383`).

### What changes in ADR-0098 §6

Two clauses change, each for a stated reason, and two are made exact. Every other clause
stands. This record is `Proposed` and supersedes nothing; the `Supersedes` and `Superseded-by`
pair that names the two changed clauses is written when it is accepted.

Changed:

- **"It is computed so that the float just below one half rounds to 0."** §1: a coordinate
  within 1/512 of a pixel below a half rounds up. Measured in WebRender (bug 2004666), and at a
  ratio of 1.5 the tie is the common case.
- **"A layer whose transform is animating composites at its fractional offset."** That it "is
  not re-snapped each frame" stands and is §3's rest frame. The offset changes for a
  translation: it is carried in whole device pixels. The clause describes a compositor that
  holds the layer as a texture. This engine draws a transform layer's content into its parent's
  target, and there a fractional offset puts every pair of abutting fills under the scope at the
  blend measured above (`[221, 0, 34]` for an edge at 7.75) on every frame of the motion, with
  every glyph resampled. A matrix that scales or rotates still carries its content unsnapped.

Made exact:

- **"Scroll offsets snap as translations."** A scroll offset is a layout input and no
  translation holds it, so the offset snaps where the viewport reads it (§6).
- **"Border and stroke widths are resolved to whole device pixels during layout."** That holds
  for a width layout reads. A width that is only painted is resolved at paint by the same
  function, and the engine resolves every band again in device pixels (§5).

### What each change builds

The first change builds §1, §2, §3 without `Grid::Carried`, §4, the engine half of §5, §6 with
the layout contexts' `device_pixel_ratio()`, and §7, with the tests of the first eleven target
rows. It moves every readback that sampled an antialiased axis-aligned edge; its pull request
says for each why the old expectation was the defect. Until `Carried` exists a moving matrix
that is not a translation makes the grid `Off`: its content is drawn unsnapped, and its edges
move by up to half a pixel on the first and the last frame of the motion.

Left to changes of their own, each a bullet of `docs/gaps.md` once this record is accepted:

| Part | Why it waits |
|---|---|
| `Grid::Carried` (§3) with its kernel and key | It needs glyph quads carried by an affine from their rest placement, and changes only the first and last frame of a scale or rotation |
| `ResolvedBorder` in painting and the first layout readers of a width (§5) | No layout reads a width today, and the engine's band already makes a uniform border whole |
| §8 | It touches stored bounds and the paint walk only, and no pixel of the first change depends on it |
| Layout-driven position animations (`AnimatedPositioned`, `AnimatedAlign`) placing their child on the device grid, as §6 does for scrolling | Each is a change of one widget; until then a box they move can differ by a pixel between frames at a fractional ratio |
| A moving scope that is already a texture (a group opacity, a filter) composited at its fractional offset with linear sampling | It restores sub-pixel motion where it costs no pass; it needs the offscreen path to accept a fractional origin and a readback that tells the two apart |

### Consequences

- Good, because a settled frame has no antialiased axis-aligned edge and the seam row passes.
- Good, because a slide, a drag and a scroll keep every box's size and replay their recordings;
  on `main` each fractional step records every chunk under the scope again.
- Good, because forgetting the statement costs at most one device pixel of size between two
  frames, and a statement that outlives its run costs nothing visible.
- Good, because no node keeps history and no frame is scheduled to detect rest.
- Bad, because a directly drawn translation moves in steps of one device pixel: at a ratio of 1
  a motion slower than one pixel a frame advances unevenly. Flutter's raster cache has the same
  property (`RasterCacheUtil::GetIntegralTransCTM`,
  [source](https://flutter.googlesource.com/mirrors/engine/+/HEAD/flow/raster_cache_util.h)).
- Bad, because every transform site, every manual `ViewportOffset` and every caller of
  `PaintEffects::with_transform` breaks (allowed before 1.0).
- Bad, because a painter can no longer place a settled axis-aligned edge between two pixels.
- Bad, because a scroll or a layout-driven move under a scale above the ratio layer is not on
  the grid and re-snaps each frame.
- Neutral, because hit testing uses the true matrix and paint a whole-pixel one, under half a
  pixel apart.

### Confirmation

- The compiler: `TransformLayer::new` and a bare-matrix `with_transform` do not exist; `Fitted`
  has no constructor outside `GpuStateStack`'s three functions and the instance builders take
  it; `ViewportOffset::begin_layout` takes the ratio; an authored `Border` has no `paint`.
- `const` assertions: the two sizes of the cost row, and `FragmentOp`'s existing bound
  (`crates/flui-rendering/src/context/paint.rs:118-121`) with `PaintTransform` in place of `Matrix4`.
- The tests of "Targets", by name.
- `a_grid_follows_the_rest_frame` (`flui-engine`, *new*): one row per cell of §3's table.
- `harness_animated_transform_states_its_motion` (`flui-objects`, *new*): moving while a
  controller runs and while the anchored drag's position scrolls, at rest after each, and at
  rest after a run that ends with a status change and no new value.
- `a_moving_layer_grows_its_footprint_by_a_pixel` (`flui-layer`, *new*).
- `a_viewport_lays_out_at_a_whole_device_pixel_of_its_offset` and
  `a_ratio_change_lays_out_the_nodes_that_read_it` (`flui-objects` harness, *new*).
- `placed_glyphs_move_with_whole_pixels` (`crates/flui-painting/tests/parley_oracle.rs`) keeps
  passing, with a row where the top's fraction is 0.5 or more and the row is the next one.
- `sliver_clip_seam_readbacks` joins the readback filters of `.github/workflows/ci.yml` and
  `.github/workflows/nightly-platforms.yml`.

## Pros and cons of the options

### 1. Stated motion, rest frame, whole-pixel carriage (chosen)

- Good, because all three kinds of frame are sharp and keep sizes, and the damage rule is
  unchanged but for a one-pixel kernel.
- Good, because the fraction of a moving chunk's translation is constant, so its recording
  replays.
- Good, because the statement comes from `Animation::is_animating()`, which the transitions and
  the drag already answer.
- Bad, because slow motion at a low ratio advances in visible steps.
- Bad, because an author who animates by rebuilding has to know `Transform::motion`.

### 2. Stated motion, fractional offset drawn directly

The option closest to the chosen one, and ADR-0098 §6's wording.

- Good, because motion is continuous at any speed.
- Bad, because abutting fills under the scope blend with what is behind them on every frame of
  the motion: the seam this record exists to close, which `docs/gaps.md` cites from Flutter as
  [flutter#166822](https://github.com/flutter/flutter/issues/166822).
- Bad, because a hard clip inside the scope cannot be a scissor at a fractional offset, and
  glyphs need a sampled quad or a vertical subpixel bin: three new raster paths.
- Bad, because a statement that outlives its run leaves the content blurred, where option 1
  leaves it sharp.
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
  ([change 2175553002, bug 521364](https://codereview.chromium.org/2175553002);
  [a later report](https://www.bennadel.com/blog/3399-sanity-check-chrome-63-still-causes-blurry-borders-with-percentage-based-css-translation.htm))
  and Firefox a visible snap when the animation ends
  ([bug 1529260](https://bugzilla.mozilla.org/show_bug.cgi?id=1529260)).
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
- Bad, because motion inside a chunk (a child painted at an offset) reaches the engine as new
  content, not as a changed transform, and is not seen.
- Bad, because the raster side would hold state per scene node across versions that the owner
  cannot see or test headless.

### 6. Every scope's translation rounded, no statement

- Good, because nothing is declared and nothing is drawn between pixels.
- Bad, because content inside a settled scope and content beside it round separately, so an
  edge they share can open or overlap by a pixel: the wobble WebRender records for content
  snapped against its own cache's node (bug 2004666).
- Bad, because a scope that scales still re-snaps each edge every frame.
- Bad, because motion that is not a scope (a child painted at an offset) is untouched.

## More information

What the other engines do, with what this record takes:

- **WebRender** snaps a primitive through a snapping transform that takes an animated property
  binding as the identity (`calculate_snapping_transform`, `spatial_tree.rs:1224-1265`,
  [source](https://doc.servo.org/src/webrender/spatial_tree.rs.html)), which is §3's rest frame.
- **Chromium** rounds the screen translation of a scrolling node unless the node or an ancestor
  may animate (`TransformTree::UpdateSnapping`, `to_screen_is_potentially_animated`,
  [`cc/trees/property_tree.cc`](https://chromium.googlesource.com/chromium/src.git/+/main/cc/trees/property_tree.cc)):
  a statement from the animation system, as §2.
- **Flutter** takes a hint per picture, `willChangeHint`, that turns its raster cache off
  ([`SceneBuilder.addPicture`](https://api.flutter.dev/flutter/dart-ui/SceneBuilder/addPicture.html)),
  and snaps a cached layer's translation to whole pixels (`raster_cache_util.h`); an engine
  build flag turns that snapping off
  ([flutter/engine#34002](https://flutter.googlesource.com/mirrors/engine/+/refs/heads/flutter-3.2-candidate.0%5E%21/)).
  Its uneven borders at fractional ratios are
  [flutter#151065](https://github.com/flutter/flutter/issues/151065) and
  [#90926](https://github.com/flutter/flutter/issues/90926), which §5 answers.
- **GPUI** turned off rounding in its layout engine because it broke pixel-exact images at a
  ratio that is not a power of two
  ([zed#31836](https://git.secluded.site/zed/commit/f738fbd4f8754ae83c720a5b3cb81e8dc3315ee5)):
  layout stays unrounded here and the engine snaps after composing.

Revisit the whole-pixel carriage when the last row of "What each change builds" is measured, or
when an application reports stepped motion at a ratio of 1 that a texture cannot take.
Revisit `TIE_REACH` if a host reports a ratio whose device coordinates fall within 1/512 below
a half by arithmetic and not by rounding error.
