# ADR-0447: A subtree's filter and its group blend are paint effects

- **Status:** Proposed (2026-12-14)
- **Date:** 2026-12-14
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (§4's footprint and kernel and §6's read closure hold a filter's bounds and damage; "What
  acceptance changes in accepted records" quotes the one clause this record would change),
  [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md) §6 and
  [ADR-0099](ADR-0099-save-layer-region-and-blend.md) (a layer composites its whole region with
  its recorded mode),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (content snaps in its rest frame and a moving translation is carried in whole device pixels),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (a frame's offscreen targets are one render graph),
  [ADR-0253](ADR-0253-retained-paint-captures-hold-slots-for-nested-boundaries.md) (a node's
  effects live in the enclosing boundary's content),
  [ADR-0098](ADR-0098-owned-f64-geometry-values.md) §6 (covering bounds round outward),
  [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (the perf scenario that holds a group's cost)
- **Sources:** `flutter/flutter@493b58a7` (3.50.3), `androidx/androidx@e9de927a`,
  `linebender/vello@2589c7fa`, `google/skia@dd62fdef`, each cited inline with its path and
  lines; [Filter Effects Module Level 1](https://www.w3.org/TR/filter-effects-1/) and
  [Compositing and Blending Level 1](https://www.w3.org/TR/compositing-1/), read on 2026-12-14

## Context and problem statement

A render object states its own paint effects as one value, `PaintEffects`
(`crates/flui-rendering/src/traits/paint_effects.rs`): an opacity, a clip and a transform, nested
in that order, outermost first. The paint walk builds their layers inside the enclosing
boundary's content, and a change of one value patches its layer without running `paint`
(`own_effect_layers`, `crates/flui-rendering/src/pipeline/owner/paint/effect_layers.rs`).

Four effects have no producer:

| Fact | Evidence |
|---|---|
| `ColorFilterLayer` and `ImageFilterLayer` exist and the engine lowers both, and no render object pushes either | `crates/flui-engine/src/layers/dispatcher/layer_scope.rs` (`enter_layer`), [gaps.md](../gaps.md#no-widget-filters-its-subtrees-colours-or-pixels) |
| `OpacityLayer` carries a blend mode and the engine composites the group with that mode in one step, and only tests build one | `OpacityLayer::with_blend` (`crates/flui-layer/src/layer/opacity.rs`), `push_opacity_blend` (`crates/flui-engine/src/layers/dispatcher/state_stack.rs`) |
| An opaque source-over group is spliced into its parent, so nothing can ask for an isolated group at full opacity, which a mask needs | `opacity_is_identity` (`layer_scope.rs`), `composites` (`crates/flui-engine/src/layers/compositor.rs`) |
| `ShaderMaskLayer` masks by a shader. Nothing masks one widget by another | `crates/flui-layer/src/layer/shader_mask.rs` |
| Each effect layer opens a saved layer of its own: a node with an opacity and a colour filter costs two offscreen targets | `enter_layer`: `Layer::Opacity` and `Layer::ColorFilter` each call a `save_layer*` |
| A saved layer already takes an alpha, a blend mode, a chain of colour filters or one image filter, and a clip applied to the finished group | `save_layer_impl` (`crates/flui-engine/src/painter/layer.rs`) |
| A layer blur's sigma is taken in device pixels whatever the transform, while a transform filter in the same chain is mapped through it | `push_image_filter` (`state_stack.rs`), `device_reach` (`crates/flui-layer/src/damage/closure.rs`): "The renderer takes a filter's sigma and radius as physical pixels whatever the transform" |

Flutter gives each effect a render object and a composited layer, in the order the widgets nest.
Its record for the same behaviours, read at 3.50.3:

| Behaviour | Evidence |
|---|---|
| A colour filter's setter calls `markNeedsPaint`: animating the filter paints the subtree every frame | `packages/flutter/lib/src/widgets/color_filter.dart:63-66` |
| An image filter and an opacity avoid that by making the object a repaint boundary, a layer and a recorded picture per effect | `widgets/image_filter.dart:90-101`, `rendering/proxy_box.dart:897-900` |
| A filter that changes nothing keeps its layer and its save layer, and the author is told to switch it off by hand | `widgets/image_filter.dart:20-29` |
| The raster side recovers at run time what the nesting split: an opacity is handed down to children that can take it, a colour filter takes it only when it commutes | `engine/src/flutter/flow/layers/opacity_layer.cc:50-57`, `color_filter_layer.cc:49-62`, `image_filter_layer.cc:74-79`, `display_list/dl_builder.cc:726-728` |
| A filter layer's bounds use an integral transform only when a raster cache is present, and its paint snaps only then: bounds and pixels disagree at a fractional offset (#105674, a blur over a scrolled list shows edges) | `flow/layers/image_filter_layer.cc:31-34`, `:125-130` |
| Impeller truncates a save layer's size when it carries an image filter and rounds it out otherwise, with a note that the first can flicker (#144213) | `engine/src/flutter/impeller/display_list/canvas.cc:1878-1901` |
| A save layer is "relatively expensive": a render target switch and its memory | `engine/src/flutter/lib/ui/painting.dart:6991-6999`, `rendering/proxy_box.dart:882-885` |
| A filter built from the child's bounds had to choose between the size and the paint offset (PR #73613, unmerged); golden files of a filtered subtree missed offsets (PR #116229); a native view cannot sit under a filter layer (PR #188542) | the pull requests |

Where do a colour filter, an image filter, a group blend mode and a widget mask sit in paint, in
what order with opacity, clip and transform, in which space are their lengths and bounds, and
what layer carries an isolated group?

## Decision drivers

- A change of an effect's value (a blur radius, a tint, an alpha, a blend mode) runs no `paint`
  of the subtree: filters are animated, and the update-only path is what `PaintEffects` exists
  for.
- A node's own effects cost one offscreen group where the engine can draw them as one, never one
  per effect by construction.
- A filtered node's bounds and damage come from the effect value and the scene, in one space and
  with one rounding, and the node's own clip bounds them.
- The order is a property of a type, not a convention each producer repeats.
- An effect value is pure in the object and its size: no user code, no paint offset.
- The pipeline crates take the smallest change: layers the engine already lowers are used before
  a new kind is added.
- Layout, hit testing and semantics of a filtered or blended subtree are the subtree's.

## Considered options

1. Fields of `PaintEffects` in one fixed order: the group composite, the clip, the filter, the
   transform.
2. The same fields with the filter outside the clip.
3. A blend field beside the opacity, each its own step.
4. Paint scopes: `PaintContext::with_color_filter`, `with_image_filter` and `with_blend_group`.
5. A render object and a composited layer per effect, each a repaint boundary, as in Flutter.
6. A per-node effect graph, as Skia's image-filter DAG and SVG's filter primitives.
7. Composition from the existing `ShaderMask` and `BackdropFilter`.
8. A new group layer kind beside `OpacityLayer`.
9. A retained texture per group, composited again when only the composite changes.

## Decision

Chosen option: 1, because it is the order one saved layer already applies, so a node's effects
can be one group, because it keeps the update-only path for every effect, and because the
node's clip then bounds everything the node draws.

### Targets

| Target | Bar | Held by |
|---|---|---|
| A change of a filter's value, an alpha or a blend mode | 0 render objects painted | `a_filter_change_does_not_repaint_the_child` |
| A node with an alpha and a blend mode | 1 offscreen group | `a_half_transparent_blend_group_composites_once_against_the_page` |
| A disabled filter | 0 layers | `a_disabled_image_filter_pushes_no_layer` |
| A filter or a composite whose value changes no pixel | 0 offscreen groups | `an_identity_filter_opens_no_group` |
| A read of `paint_effects` on a filtered node | 0 allocations | `harness_a_filtered_nodes_effects_read_allocates_nothing` |
| A repaint inside a mask | damage inside the mask's bounds | `a_repaint_inside_a_mask_damages_the_masks_bounds_alone` |
| A blur at device pixel ratio 2 | twice the device kernel of ratio 1 | `a_blur_keeps_its_logical_radius_at_any_pixel_ratio` |
| One group's cost | the render passes and texture copies one group adds, held as counts | a perf scenario of the blend group under `flui_testing::perf::Baselines` |

### §1 A subtree filter is a field of `PaintEffects`

```rust
// crates/flui-rendering/src/traits/paint_effects.rs
#[non_exhaustive]
pub struct PaintEffects {
    pub opacity: Option<PaintOpacity>,     // the group composite (§3)
    pub clip: Option<PaintClip>,
    pub filter: Option<PaintFilter>,
    pub transform: Option<PaintTransform>,
    pub track: Option<Arc<TransformTrack>>,
}

impl PaintEffects {
    #[must_use]
    pub fn with_filter(self, filter: PaintFilter) -> Self;
}

/// A filter over everything a node paints, stated in the node's own space.
#[derive(Debug, Clone, PartialEq)]
pub struct PaintFilter(/* shared, private */);

impl PaintFilter {
    pub fn color(filter: ColorFilter) -> Self;
    pub fn image(filter: ImageFilter) -> Self;
}
```

`PaintFilter` has no public field and two constructors, so every value the scene receives went
through them (§8). It shares its filter: the object builds it in the setter that takes the
filter, and `paint_effects` clones a reference count, as it does for a path clip and a track. A
coordinate query that builds the value to read `transform` allocates nothing.

A filter lowers to `ColorFilterLayer` or `ImageFilterLayer` at the node's origin, with a zero
layer offset. `RenderColorFiltered` and `RenderImageFiltered` are proxies whose `paint_effects`
returns the field. A setter that changes the filter's value reports
`COMPOSITED_LAYER_UPDATE`. A setter that adds or removes the field (`enabled`) reports `PAINT`,
since the layer count changes, and so does a change from a colour filter to an image filter,
which the walk's layer-kind compare refuses to patch.

A filter whose value changes no pixel (an identity matrix, a zero sigma) keeps its layer in the
scene, so an animation through that value changes no structure, and the engine opens no group
for it: an inert saved layer splices its children (`composites`). The identity test for a
colour matrix exists (`ColorFilterLayer::is_identity`); the one for an image filter is added
with the field.

### §2 The order is the group composite, the clip, the filter, the transform

Outermost first. With `C` what the node and its children paint in the node's own space, the
node shows `composite(backdrop, alpha × clip(filter(C)), mode)`.

- **The transform is innermost**, as today: the clip, the filter and the composite are stated
  in the node's own space, and the transform maps the children into it.
- **The filter is inside the clip.** The clip cuts the filter's output: a blur does not spill
  past the node's clip, and a filter that gives colour to transparent pixels
  (`modifies_transparent_black`, a `Mode` filter with `SrcOver`) fills the clip and no more. The
  scene already has the rule that makes this the bound: "a clip over a scope with a kernel
  bounds it by the clip, its kernel spent" (ADR-0304 §4). A node that wants the blur to spill
  puts the filter on a parent node.
- **The composite is outermost.** A group alpha fades the finished picture, and it does not
  commute with a filter that adds an offset or blends a colour. The blend mode is the one step
  that reads what is behind the node, so nothing of the node can sit outside it.
- **A node that needs another order uses a child node**, as today. The fields are never
  reordered.

A destructive mode on a node's composite (§3) changes the whole region the clips above the node
allow (ADR-0102 §6). The node's own clip is inside the composite and does not bound it.

This is the order CSS gives an element: "first any filter effect is applied, then any clipping,
masking and opacity" (Filter Effects Level 1, the `filter` property), with the element blended
as an isolated group (Compositing and Blending Level 1, §3.1 and §3.2: "first any filter
effect is applied, then any clipping, masking, blending and compositing", and whatever creates
a stacking context "must be considered an 'isolated' group"). It is the order of one Skia save
layer, whose paint "applies alpha, SkColorFilter, SkImageFilter, and SkBlendMode when restore()
is called" under the clip in force (`include/core/SkCanvas.h:615-616`), and of a Compose
`graphicsLayer`, which holds `alpha`, `clip`, `renderEffect`, `blendMode` and `colorFilter` on
one layer (`compose/ui/ui/src/commonMain/kotlin/androidx/compose/ui/graphics/GraphicsLayerScope.kt:60-242`)
and whose blur is "explicitly clipped to the content bounds"
(`compose/ui/ui/src/commonMain/kotlin/androidx/compose/ui/draw/Blur.kt:103-106`, `:116-143`).

### §3 The group composite is one step, and `OpacityLayer` is the group layer

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PaintOpacity { /* alpha, blend, isolated: private */ }

impl PaintOpacity {
    pub const fn new(alpha: f64) -> Self;        // source-over, as today
    pub const fn isolated() -> Self;             // alpha 1, source-over, kept as a group
    #[must_use]
    pub const fn with_blend(self, mode: BlendMode) -> Self;
    pub const fn alpha(self) -> f64;
    pub const fn blend(self) -> BlendMode;
}
```

A node's group is drawn once and composited once, with its alpha and its mode. The two are not
ordered against each other, so a half-transparent multiply group is one offscreen target. A
blend inside an opacity would blend with the empty target of the opacity group, and an opacity
inside a blend would cost a second target.

No layer kind is added. `OpacityLayer` already holds the alpha and the mode, the engine already
composites both in one pass, and the scene already knows that a mode which does not keep the
destination under a transparent source reaches every pixel the clips allow. It gains one field,
the isolation: a group at alpha 1 and source-over that is still drawn into a target of its own.

Whether a composite changes nothing is one predicate in `flui-layer`, on `OpacityLayer`: alpha
1, source-over, not isolated. `PaintContext::with_opacity`, the effect lowering and the engine's
`enter_layer` read that predicate. `with_opacity` today tests the alpha alone.

A group pushes no layer when its composite cannot change a pixel: no content or alpha 0, under
a mode that keeps the destination under a transparent source
(`BlendMode::keeps_destination_under_transparent_source`). Under any other mode an empty or
transparent group still composites: an empty `DstIn` group erases what is under it.

`RenderBlendGroup` is a proxy whose `paint_effects` returns the mode. A setter that changes the
mode or the alpha reports `COMPOSITED_LAYER_UPDATE`.

### §4 A mask is two groups

`RenderMask` has two children, the content first. Its own effects are
`PaintOpacity::isolated()`. Its `paint` paints the content and then the mask child inside
`ctx.with_opacity(PaintOpacity::new(1.0).with_blend(BlendMode::DstIn), …)`, the scope that
exists. The content is multiplied by the mask's alpha inside the isolated group, and the group
is composited source-over.

The mask child is laid out tight at the content's size. It is painted and is neither hit nor
published to semantics. A mask hides pixels and not hits: hit testing is the content's
geometry. An empty mask child hides the content, by §3's rule for `DstIn`.

A mask is not a field: a field is a value pure in the object and its size, and a mask is a
subtree that paints.

### §5 A filter is a function of the size, and its lengths are the node's

`paint_effects(size)` is the only input. The value has no paint offset, and the lowering moves
a transform filter to the node's origin with `ImageFilter::try_translated`, the function the
backdrop filter's lowering calls, so a filter stated about a point of the box stays about that
point wherever the box is painted. An object whose filter depends on its size keeps the
description as data (a scale and an `Alignment`) and builds the `PaintFilter` when layout
commits the size. No closure reaches `paint_effects`.

A sigma and a radius are lengths in the node's own space, as its clip is. The engine multiplies
them by the largest scale of the map from that space to the surface where it lowers a filter:
`push_image_filter` holds that map and already maps a transform filter through it. One engine
function converts a filter's lengths, and the lowering of a subtree filter and of a backdrop
filter both call it: a blur
authored at 4 covers the same logical distance at any device pixel ratio and under any ancestor
scale. The scale is read from the live map on each frame. No layer stores a converted length,
so a pixel-ratio change or a patched ancestor transform leaves no stale copy.

Skia separates the same two spaces in types: filter parameters "such as blur sigma" are
`ParameterSpace` and are mapped into `LayerSpace` before a filter is evaluated
(`src/core/SkImageFilterTypes.h:101-168`), and Flutter maps the filter through the matrix
(`flow/layers/image_filter_layer.cc:94-95`).

### §6 Bounds, rounding and damage are the scene's, in one space

A filter effect adds no bounds rule of its own.

- **One space.** The filter layer sits at the node's origin in its boundary's content, where
  the node's chunks are. The scene maps a bound through the chain once and rounds it outward
  once, at the surface (ADR-0304 §4, ADR-0098 §6). No layer is drawn through an integral
  transform that its bounds were not computed with.
- **Outset.** A filtered scope's footprint grows by the filter's reach in the filter's own
  space, mapped at the largest scale of the chain, plus one device pixel for each pass, which
  the renderer's rounding up of the kernel's half-width can add. The footprint never covers
  less than the renderer draws.
- **The clip spends the outset.** With the filter inside the clip (§2), a node that clips has
  a footprint inside its clip.
- **Whole pixels.** A group's target is a rectangle of whole root pixels at a whole-pixel
  origin: the engine's `RootRect`, `AttachmentOrigin` and `TexelRect`
  (`crates/flui-engine/src/pixel_space.rs`) admit nothing else, and only
  `RootRect::in_attachment` converts between them. A group's texels are the surface's pixels.
  Content inside a group lands on the device pixels it would land on without the group, and a
  group is never resampled. A blur's target is aligned so that its downsample texel centres
  survive a move by whole pixels (`blur_grid_alignment`,
  `crates/flui-engine/src/filters/blur.rs`).
- **Motion.** A filtered subtree under a moving translation is carried in whole device pixels
  (ADR-0425 §3), and a viewport lays out at a whole device pixel of its scroll offset
  (ADR-0425 §6), so a blur over scrolled content reads the same texels on every frame of the
  scroll.
- **An isolated group bounds what is composited inside it.** A composite that does not keep
  the destination under a transparent source can only remove what its target already holds.
  Inside an isolated group the target is the group's own, so the pixels it can change lie
  inside the bounds of the group's content. The scene's chain states that: a group stops an
  `Everywhere` below it at the union of the group's content bounds. A mask's footprint is then
  the bounds of its content and its mask child. Without the rule it is every pixel the clips
  above the mask allow, which is an over-report and never a wrong pixel.
- **A changed effect damages its old and new bounds** (ADR-0304 §4). The paint walk does not
  run, and the raster side draws the group again inside the damage.

### §7 A group's cost, and who may avoid it

A group is one offscreen target of its footprint and one composite. Measured on this
container's software Vulkan (Mesa 25.2.8 lavapipe, four cores), from recording to the last
readback byte, criterion median of 20 samples:

| Tree over 512 × 512, two overlapping rectangles under the layers | no layer | one | two nested |
|---|---|---|---|
| `OpacityLayer`, alpha 0.5, `SrcOver` | 1.54 ms | 4.91 ms | 6.66 ms |
| `OpacityLayer`, alpha 0.5, `Multiply` | 1.55 ms | 4.46 ms | 6.07 ms |
| `OpacityLayer`, alpha 1, `DstIn` | 1.53 ms | 4.64 ms | 7.25 ms |
| `ColorFilterLayer`, greyscale matrix | 1.61 ms | 5.98 ms | 9.32 ms |
| `ImageFilterLayer`, blur of sigma 3 | 1.62 ms | 12.55 ms | 22.12 ms |

These rows come from a local variant of the `offscreen_resource_cache` bench that nests the
layer named in the row. The variant is not in the repository. The bench as committed measures
the shader-mask group: `FLUI_REQUIRE_GPU=1 cargo heli bench -p flui-engine --features testing
--bench offscreen_resource_cache -- mask_depth` gave 3.53, 11.58, 36.09 and 71.71 ms for 0, 1,
4 and 8 nested masks over 512 × 512, and 0.50, 1.20, 3.13 and 9.47 ms over 128 × 128.

A composite group costs 1.6 to 3.4 ms over 512 × 512 on lavapipe, 6 to 13 ns a pixel, and the
cost grows with the group's area. A colour-filter group costs 3.3 to 4.4 ms, a blur of sigma 3
about 10 ms and a shader mask about 8 ms. A widget mask is two groups. A software rasteriser
pays for every pixel on the CPU, so these are the shape of the cost and not a hardware figure:
at that rate a group over a 1080p window takes 13 to 27 ms on lavapipe. The cost on a
hardware GPU is not measured. The change that builds the blend group commits a perf scenario
for one group and holds its render passes and texture copies with `Baselines`, and the run on
a desktop GPU and a tiling mobile GPU is a row of `platform-parity.toml`.

Three rules follow:

- **The engine avoids a group only where the pixels are equal.** It already draws a
  source-over opacity group without a target when its draws are disjoint
  (`try_elide_opacity_segment`, `crates/flui-engine/src/painter/opacity_elision.rs`), the
  check Flutter's display list and Impeller make (`dl_builder.cc:726-728`,
  `impeller/display_list/canvas.cc:1848-1854`). No author-facing switch trades pixels for
  speed. Compose's `CompositingStrategy.ModulateAlpha` is such a switch, and it "can provide
  different results" when content overlaps
  (`compose/ui/ui-graphics/src/commonMain/kotlin/androidx/compose/ui/graphics/layer/CompositingStrategy.kt:56-66`).
- **One node may become one group.** Today each of a node's effect layers opens its own saved
  layer. §2's order is the order of one saved layer (the filter, then the clip applied to the
  finished group, then the alpha and the mode), so the engine may open one for a node's
  composite, clip and colour filter, when the mode keeps the destination under a transparent
  source. A chain of colour filters in one saved layer can then run as one pass. That fold is
  an engine change with its own measurement. This record requires only that it stay exact.
- **No group's pixels are kept between frames.** A kept texture is option 9.

### §8 Failure paths

- **An invalid filter cannot reach the scene.** `PaintFilter::image` makes a sigma or a radius
  that is negative or not finite zero, and `PaintFilter::color` makes a matrix with a value
  that is not finite the identity: the stage filters nothing and the subtree is shown. This is
  the rule `PaintOpacity::new` follows for an alpha. A finite length past the engine's sampling
  budget is the engine's to refuse (`GpuResources::admit_effect_work`), as for a backdrop
  filter.
- **A transform filter that cannot follow its node** (the move leaves a coefficient that is not
  finite) keeps the filter as stated, with a warning, as the backdrop filter's lowering does.
- **No user code runs.** `paint_effects` stays pure, so a filter effect adds no point where a
  callback, a `Drop` or a waker runs under the walk. A panic in an object's `paint_effects`
  poisons the frame, as today (`PoisonPhase::Paint`, `PoisonPhase::LayerUpdate`).
- **Nesting.** A group counts toward the engine's limit of 64 nested effects, past which the
  engine opens no layer and records a typed limit error (`RecordError::Limit`,
  `save_layer_impl`).
- **A patch that cannot apply.** A change of layer kind at one position is refused by the
  layer-kind compare and repaints the boundary.

### §9 A colour operation on one draw is the draw's

An image's tint and inversion are colour operations on one draw. They compose in the draw's own
colour filter and open no group: `RenderImage` returns no `PaintFilter`. The composed colour
filter is a value of `flui-painting`, whose stages apply left to right, each on straight alpha
and clamped to `0.0..=1.0`, the arithmetic `color_filter.wgsl` holds for a layer's filter and
an image draw alike. Nested subtree filters and a composed draw filter of the same stages give
the same pixels. Its representation is `flui-painting`'s to choose inside the size its
`DrawOp` asserts.

### §10 A native view

The scene has no form for a native view
([gaps.md](../gaps.md#no-native-views-inside-the-ui-web-view-map-video)), so there is nothing
to filter and this record builds no rule. An external texture is content: its pixels are drawn
into the group and filtered, blended and masked like any other.

The effects of this record change pixels FLUI rasters. A view the OS composes has no pixels in
a group. The record that brings native views answers, from the effects on a placement's chain,
what a view under a filter, a mask or a group that composites does, and the answer is not a
view shown unfiltered over filtered content.

### What acceptance changes in accepted records

A `Proposed` record supersedes nothing. Accepting this one supersedes one clause:

| Record | Clause | What it becomes |
|---|---|---|
| ADR-0304 §4 | "the renderer takes a blur or morphology kernel in physical pixels whatever the transform, so a bound in the boundary's space, which a shrinking ancestor shrinks, cannot hold it" | The renderer scales a kernel by the map from the filter's space to the surface (§5). A filter's spread has two parts: its reach in the filter's own space, mapped at the largest scale of the chain, and the device pixels the renderer's rounding adds, one a pass (§6). The device pixels ADR-0425 added to the kernel stand |

It also rewrites, in the changes that build each section: the sentences of
`crates/flui-rendering/ARCHITECTURE.md` and of `PaintEffects`' documentation that give opacity,
clip and transform as the whole order, the `ImageFiltered` and "`blend` on `PaintOpacity`" rows
of "Deferred producers", and the sentence of `crates/flui-layer/src/damage/closure.rs` that
states the renderer's kernel.

### Consequences

- Good, because a filter, an alpha and a blend mode animate without a `paint` of the subtree,
  where Flutter repaints for a colour filter and adds a boundary for the others.
- Good, because a node's alpha and blend mode are one group by construction, and its filter and
  clip can join that group without a change of pixels.
- Good, because a node's clip bounds its blur and its tint, so the footprint of a clipped node
  never exceeds its clip.
- Good, because a blur keeps its logical radius at every pixel ratio and under every scale.
- Good, because the blend group and the mask need one field on a layer that exists.
- Bad, because a backdrop blur at a device pixel ratio other than 1 draws a wider kernel than
  it does today: its sigma becomes logical. The change is a changelog entry of the change that
  builds §5.
- Bad, because `PaintOpacity` and `OpacityLayer` are named for the alpha and now carry a mode
  and an isolation. A rename moves every opacity producer and is not made here.
- Bad, because a blur that should spill past a clip, or an opacity inside a filter, needs a
  second node.
- Bad, because a mask costs two groups, and a destructive mode on a node reaches every pixel
  the clips above it allow.
- Neutral, because the text contrast audit already answers `UnresolvedEffect` for text under a
  filter, a mask or a group that is not plain source-over.
- Neutral, because a node with effects is still no repaint boundary: its layers live in the
  enclosing boundary's content (ADR-0253).

### Confirmation

- The compiler: `PaintEffects` and `PaintOpacity` are `#[non_exhaustive]` and `PaintFilter` has
  no public field, so no crate builds an effect outside the constructors or states another
  order. `enter_layer` and `exit_layer` match `Layer` with no wildcard, and `ImageFilter` is
  exhaustive, so a new filter or layer does not compile until each lowering has an arm.
- §1 and §2, in `flui-rendering`'s tests:
  `a_node_with_a_clip_and_a_filter_cuts_the_filters_output` on an object that returns both,
  `a_filter_change_does_not_repaint_the_child`, `a_disabled_image_filter_pushes_no_layer`,
  `an_identity_filter_opens_no_group` (an engine test over `GpuWork`), and
  `harness_a_filtered_nodes_effects_read_allocates_nothing` under `CountingAllocator`.
- §1 and §6, as engine readbacks on lavapipe: a row per filter kind,
  `a_filtered_subtree_at_an_offset_paints_at_that_offset` and
  `a_blurred_subtree_at_a_fractional_scroll_offset_repaints_without_an_edge`, which compares a
  partial frame with a full one.
- §3: `a_blend_group_blends_as_a_whole_with_what_is_behind_it`,
  `a_half_transparent_blend_group_composites_once_against_the_page`, which also records one
  offscreen group, and `children_of_a_blend_group_do_not_blend_with_the_backdrop`.
- §4: `a_mask_multiplies_its_content_by_the_masks_alpha`,
  `a_mask_at_a_fractional_offset_leaves_no_edge`, `a_masked_subtree_is_hit_where_its_content_is`,
  `a_mask_child_is_not_hit_or_published` and `an_empty_mask_hides_its_content`.
- §5: `a_blur_keeps_its_logical_radius_at_any_pixel_ratio`, a readback at ratios 1 and 2 for a
  subtree filter and a backdrop filter, and
  `a_filter_about_the_boxs_centre_follows_the_size_and_not_the_offset`.
- §6: `a_repaint_inside_a_mask_damages_the_masks_bounds_alone` in `flui-layer`'s tests, and the
  footprint rows of the fractional-offset readbacks.
- §7: the blend group's perf scenario, held by `flui_testing::perf::Baselines`.
- §8: `a_filter_with_a_parameter_that_is_not_finite_filters_nothing`.
- §9: `an_inverted_tinted_image_inverts_after_the_tint`, which also records no offscreen group.
- Hit testing: `a_filtered_subtree_is_hit_where_it_is_laid_out`.
- `rg 'opacity, clip, transform'` across `crates/` and `docs/` finds no sentence that gives
  three effects as the whole order.

## Pros and cons of the options

### 1. Fields in the order composite, clip, filter, transform

- Good, because the order is one saved layer's, so the engine can draw a node's effects as one
  group, and exact, since the clip and the alpha apply to the finished filter output in both.
- Good, because the value stays pure in the object and its size, and every effect keeps the
  update-only path.
- Good, because the three existing fields keep their relative order: no existing producer's
  layers move.
- Good, because CSS, Skia's save layer and Compose's graphics layer use this order, so an
  author's expectation of a clipped blur holds.
- Bad, because one order cannot serve every wish, and the others cost a node.

### 2. The filter outside the clip

- Good, because a blur spills past the node's clip, which is what Flutter's
  `ImageFiltered(child: ClipRect(…))` shows.
- Bad, because the node's footprint exceeds its clip by the kernel, and a filter that colours
  transparent pixels reaches every pixel the clips above the node allow, on a node that states
  a clip.
- Bad, because the clip of a saved layer applies to the finished group: this order cannot use
  it, and the node's composite, clip and filter cannot be one saved layer's three members.

### 3. A blend field beside the opacity

- Good, because each field names one thing.
- Bad, because the two orders are both wrong for one node: the blend inside the opacity blends
  with an empty target, and the opacity inside the blend costs a second group for a result one
  composite gives.
- Bad, because the engine and `OpacityLayer` already hold the two as one composite.

### 4. Paint scopes

- Good, because nesting is free, and the shader mask and the backdrop filter are scopes today.
- Bad, because a scope is opened inside `paint`: a change of filter or mode repaints the
  node's fragment, the cost Flutter's `ColorFiltered` pays.
- Bad, because the order becomes each producer's to state and a patch has no fixed position to
  compare.
- Neutral, because one scope stays in use: the mask child's group (§4), which is a child's
  group and not the node's.

### 5. A render object and a composited layer per effect

- Good, because it is what a Flutter author knows, and a widget order is the effect order.
- Bad, because the update-only path then needs a repaint boundary per effect: a scene node and
  a recorded content each.
- Bad, because the raster side must find again, at run time, which nested layers can be one
  save layer (`can_commute_with_opacity`, `kCallerCanApplyOpacity`), where one value states it.
- Bad, because its cached raster of a layer is where the integral-transform mismatch of
  #105674 came from.

### 6. A per-node effect graph

A node states a graph whose inputs are its content, its backdrop and other children, as
`SkImageFilters::Blend` and `Merge` take input filters (`include/effects/SkImageFilters.h`)
and as SVG's filter primitives name `in` and `in2`.

- Good, because the filter, the blend, the mask and the backdrop filter become one model, and
  an order is whatever the graph says.
- Good, because a mask is one node of the graph and not a second render object.
- Bad, because the structure guard is a layer-kind compare at fixed positions, and a graph
  needs a graph compare and a damage fold over arbitrary inputs.
- Bad, because nothing in the catalogs asks for a graph that is not a chain, and
  `ImageFilter::Compose` already states a chain.
- Neutral, because the fields do not exclude it: a graph could later be one more
  `PaintFilter` constructor.

### 7. Composition from `ShaderMask` and `BackdropFilter`

- Good, because it adds nothing to the pipeline.
- Bad, because a backdrop filter filters what is behind its child and not the child, and a
  shader mask takes a shader: masking by a widget would need a snapshot of that widget, an
  image from an earlier frame.

### 8. A new group layer kind

- Good, because its name would say what it is.
- Bad, because `OpacityLayer` is that layer: a second kind is a second way to composite a
  group, with its own arms in the scene's geometry, the differ, the engine and the audit.

### 9. A retained texture per group

SwiftUI's `drawingGroup` composites a view "into an offscreen image before final display", and
Flutter's raster cache keeps a layer's pixels.

- Good, because a change of the composite alone would redraw no content.
- Bad, because a kept texture is drawn through its own rounding, which is the mismatch §6
  avoids. ADR-0425 rejected a texture per moving scope for its target's cost and because a
  texture is rastered at one position and scale.
- Bad, because it costs the group's memory for as long as the group lives, where a target from
  the frame's render graph is returned at the frame's end.
- Neutral, because the engine already replays a chunk's kept recording into the group, so the
  redraw is the raster of the group and not its recording.

## More information

- Vello states a layer as one value with the same members, `clip`, `blend_mode`, `opacity`,
  `mask` and `filter` (`vello_common/src/draw.rs:328-342`), pushed by one call
  (`vello_gpu/src/scene.rs:687`), and its GPU backend refuses a mask.
- SwiftUI makes the group an opt-in: `compositingGroup` "makes compositing effects in this
  view's ancestor views, such as opacity and the blend mode, take effect before this view is
  rendered"
  ([compositingGroup](https://developer.apple.com/documentation/swiftui/view/compositinggroup()),
  [drawingGroup](https://developer.apple.com/documentation/swiftui/view/drawinggroup(opaque:colormode:))).
  §3 makes the group the only reading of a node's alpha and mode.
- A shader mask and a backdrop filter stay paint scopes. When either becomes a field, its
  record decides its position: CSS puts a mask between the clip and the opacity.
- Revisit §7 when a group has been measured on a hardware GPU, and option 9 if a profile shows
  a group's content redrawn for a change of its composite alone at a cost a frame cannot pay.
- Revisit option 6 when a catalog widget needs an effect whose inputs are not a chain.
