# ADR-0447: A subtree's filter and its group blend are paint effects

- **Status:** Accepted (2026-12-24)
- **Revised:** 2026-12-24: §5 says what a zoom does to a kernel. §6 states what the code does
  under a projection, where nothing drawn has a bound,
  and of a filter no length bounds, whose stored bound is `Unbounded` and not a finite rect under an infinite
  kernel; `LocalReach` says its magnification. One readback holds §5's kernel rule for both filters. §1
  says that a layer shares the node's filter, and that a bicubic read is no identity. §7 states the
  region the engine cuts a group to, which it did before this record, so no change builds it. §3 and §4
  state what is built: a blend group is isolated in every mode, and the audit marks a group's clips only
  for a mode that reaches them.
- **Date:** 2026-12-14
- **Revised:** 2026-12-24 (a frame has no compositing phase, [ADR-0529](ADR-0529-a-frame-has-no-compositing-phase.md));
  2026-12-25 (a clip's edge is one unit under every map, so §6's margin has a measure everywhere,
  [ADR-0539](ADR-0539-a-clip-hides-what-lies-more-than-a-unit-past-it-whatever-map-stands-above.md));
  2026-12-26 (§5 draws a blur as it is stated under every map, by the oblique pass it named as a later
  improvement; the bounding kernel stays for a morphology)
- **Supersedes:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  §4 for the kernel a filter adds and §6 for the closures of a filter only;
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) §1, §2
  and §3 for what a node's own effects make of a reach and of a cull, and the maps above a node blurred
  by its own filter, and §7 for when a refused patch is known only;
  [ADR-0321](ADR-0321-a-motion-gate-reads-what-the-window-shows-each-frame.md) §1 for the factors an
  opacity is the product of only;
  [ADR-0468](ADR-0468-a-backdrop-filter-runs-any-image-filter-chain-planned-against-the-live-attachment.md)
  §1 for the kernels, the stated lengths and the device lengths it refuses only. Each clause is quoted
  under "What acceptance changes in accepted records".
- **Related:** [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)
  (§4's footprint and kernel and §6's read closure hold a filter's bounds and damage),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md) (the
  paint walk's reach and cull, which §6 gives an effect's reach to),
  [ADR-0102](ADR-0102-immutable-geometric-clip-composition.md) §6 (a layer composites its whole
  region with its recorded mode),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  (content snaps in its rest frame, a moving translation is carried in whole device pixels, and
  §8's stored bounds),
  [ADR-0429](ADR-0429-a-frames-image-filters-and-path-shadows-lower-onto-one-render-graph-before-replay.md)
  (a frame's offscreen targets are one render graph),
  [ADR-0253](ADR-0253-retained-paint-captures-hold-slots-for-nested-boundaries.md) (a node's
  effects live in the enclosing boundary's content),
  [ADR-0321](ADR-0321-a-motion-gate-reads-what-the-window-shows-each-frame.md) §1 (the opacity a
  presented node is shown at),
  [ADR-0098](ADR-0098-owned-f64-geometry-values.md) §6 (covering bounds round outward),
  [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (the perf scenario that holds a group's cost),
  [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (a rule takes the first rung that states it, which §8 gives a filter's parameters),
  [ADR-0309](ADR-0309-every-text-paint-attribute-crosses-the-display-list.md) §4 (`BlurSigma`,
  the bounded sigma a shadow is drawn with)
- **Sources:** `flutter/flutter@493b58a7` (3.50.3), `androidx/androidx@e9de927a`,
  `linebender/vello@2589c7fa`, `google/skia@dd62fdef`, each cited inline with its path and
  lines; [Filter Effects Module Level 1](https://www.w3.org/TR/filter-effects-1/),
  [Compositing and Blending Level 1](https://www.w3.org/TR/compositing-1/) and
  [CSS Masking Level 1](https://www.w3.org/TR/css-masking-1/), read on 2026-12-14

## Context and problem statement

A render object states its own paint effects as one value, `PaintEffects`
(`crates/flui-rendering/src/traits/paint_effects.rs`): an opacity, a clip and a transform, nested
in that order, outermost first. The paint walk builds their layers inside the enclosing
boundary's content, and a change of one value patches its layer without running `paint`
(`own_effect_layers`, `crates/flui-rendering/src/pipeline/owner/paint/effect_layers.rs`).

Four effects have no producer, and the pipeline answers for them in several places:

| Fact | Evidence |
|---|---|
| `ColorFilterLayer` and `ImageFilterLayer` exist and the engine lowers both, and no render object pushes either | `enter_layer` (`crates/flui-engine/src/layers/dispatcher/layer_scope.rs`) |
| `OpacityLayer` carries a blend mode and the engine composites the group with that mode in one step, and only tests build one. The effect lowering and the scope lowering both drop the mode | `OpacityLayer::with_blend` (`crates/flui-layer/src/layer/opacity.rs`), `push_opacity_blend` (`crates/flui-engine/src/layers/dispatcher/state_stack.rs`), `own_effect_layers` and `scope_layer` (`effect_layers.rs`) |
| The scene's `OpacityLayer` cannot ask for an isolated group at alpha 1. The engine has a flag for one, set after the layer is saved, by the shader mask alone | `force_current_layer_isolation` (`crates/flui-engine/src/layers/compositor.rs`), `crates/flui-engine/src/painter/shader_mask.rs` |
| Whether a group's composite changes nothing is tested by each of its readers, in expressions that differ | `PaintContext::with_opacity` (the alpha alone), `opacity_is_identity` (`layer_scope.rs`), `composites` (`compositor.rs`), the contrast audit (`crates/flui-rendering/src/audit/backdrop.rs`), the `effects` and `skip_paint` hooks of `RenderOpacity` (`crates/flui-objects/src/proxy/opacity.rs`), `PaintedChild::keeps_plain_order`, `OpacityLayer::is_opaque` |
| An alpha that is not a number hides the subtree in one constructor and shows it in the other | `PaintOpacity::new` (0), `unit_alpha` (`crates/flui-layer/src/layer.rs`, 1) |
| `ShaderMaskLayer` masks by a shader. Nothing masks one widget by another | `crates/flui-layer/src/layer/shader_mask.rs` |
| Each effect layer opens a saved layer of its own. A saved layer takes an alpha, a blend mode and a chain of colour filters together, or one image filter at alpha 1 and source-over | `enter_layer`, `LayerFilters` and `save_layer_with_image_filter` (`crates/flui-engine/src/painter/layer.rs`) |
| A colour filter layer with the identity matrix opens no group. An image filter layer always opens one, whatever its value | `enter_layer`: the `ColorFilter` arm tests `is_identity`, the `ImageFilter` arm does not |
| A group is drawn into a target cut to what it holds, inside the clip in force. One that reaches past its content takes that clip: the viewport, cut by the ancestor scissors and a partial frame's damage | `offscreen_layer` (`painter/bounds.rs`), `composite_region` (`painter/layer.rs`), `filter_desired_output` (`crates/flui-engine/src/painter/image_filter.rs`) |
| A foreground blur's sigma is device pixels whatever the transform. A backdrop blur's sigma is scaled by the transform on each axis, and a transform under which the device axes do not hold the kernel is a typed error | `push_image_filter` (`state_stack.rs`), `record::filter_chain::lower` (`crates/flui-engine/src/record/filter_chain.rs`), `quarter_turn_backdrops_match_baked_axes` |
| The scene keeps a filter's spread as device pixels beside each stored bound, since a bound in a boundary's space cannot hold them | `Scope::kernel` (`crates/flui-layer/src/scene/geometry/scope.rs`), `device_spread` (`crates/flui-layer/src/damage/closure.rs`) |
| A colour or image filter that colours transparent pixels has an unbounded read closure, and one such entry makes every partial frame a full one | `read_closure` and `close_over` (`closure.rs`), `direct_closures` (`crates/flui-layer/src/scene/footprint.rs`) |
| The paint walk opens its cull and widens a node's reach for the node's own transform alone | `FragmentReach::new` and `finish`, `ScopeReach::of` (`crates/flui-rendering/src/pipeline/owner/paint/reach.rs`) |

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
what order with opacity, clip and transform, in which space are their lengths and bounds, what
layer carries an isolated group, and which one function answers each question the walk, the
scene, the engine and the audit ask of them?

## Decision drivers

- A change of an effect's value (a blur radius, a tint, an alpha, a blend mode) runs no `paint`
  of the subtree on most frames of an animation, and a number of paints over the whole of it that
  the frame rate does not change: filters are animated, and the update-only path is what
  `PaintEffects` exists for.
- A node's alpha, blend mode, clip and colour filter cost one offscreen group where the engine
  can draw them as one, never one per effect by construction.
- A filtered node's bounds and damage come from the effect value and the scene, in one space and
  with one rounding, and the node's own clip bounds them.
- Each answer has one owner: whether a composite changes nothing, whether a group is isolated,
  a filter's length on the device, how far an effect reaches past its ink. A second copy of any
  of them is the defect the context table lists.
- The order is a property of a type, not a convention each producer repeats.
- An effect value is pure in the object and its size: no user code, no paint offset.
- The pipeline crates take the smallest change that keeps those owners single: layers the
  engine already lowers are used before a new kind is added.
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
10. Filter lengths in device pixels, as the foreground blur takes them today.

Four questions inside option 1 have options of their own.

A kernel the device axes cannot hold (a blur with two sigmas under a turn, any blur under a
shear or under an uneven scale that is then turned):

11. It is drawn by the axis-aligned kernel whose box bounds it.
12. Its layer is left out of the frame.
13. Its subtree is drawn unfiltered.

The reach the paint walk keeps for a node that inks under a `Decal` blur of its own:

14. Its ink grown by a bound that is linear in the sigma.
15. No bound, up to the nearest fragment clip.

The damage closure of a filter that colours transparent pixels:

16. None for a filter whose stages each read one pixel, whatever they write.
17. The region its clips allow.

A filter parameter that is NaN or infinite:

18. It cannot be built: each parameter is a type whose constructor refuses it.
19. It is normalised to `Hidden`, and the node that states the filter is skipped.
20. It is mapped to a value of its range: a sigma that is not a number is zero.

## Decision

Chosen option: 1, because it is the order one saved layer already applies to an alpha, a mode,
a clip and a colour filter, because it keeps the update-only path for every effect while the
answers the paint walk read of it stand (§6), and because
the node's clip then bounds everything the node draws. Option 10 is refused: a filter's lengths
are the node's (§5). Inside option 1 the record takes 11 (§5), 14 (§6), 16 (§6) and 18 (§8).
A group's alpha is not one of these parameters: it keeps the mapping it has on `main` (§3, §8).

### Targets

| Target | Bar | Held by |
|---|---|---|
| A change of a filter's value, an alpha or a blend mode, between two values at which the node is painted and states the field, that leaves the class and the step of its reach (§6) | 0 render objects painted | `a_filter_change_does_not_repaint_the_child`, `a_blend_mode_change_does_not_repaint_the_child` |
| A blur whose sigma animates from 0 to 40 | its boundary painted 5 times, over any number of frames; under a clip above the boundary, the content that placed it there painted in the frame after, at most 5 times | `a_growing_sigma_paints_its_boundary_once_a_step` |
| A node with an alpha and a blend mode | 1 offscreen group | `a_half_transparent_blend_group_composites_once_against_the_page` |
| A node with an alpha and an image filter | 2 offscreen groups, no more | `an_image_filter_under_an_alpha_is_two_groups` |
| A disabled filter | 0 layers | `a_disabled_image_filter_pushes_no_layer` |
| A filter or a composite whose value changes no pixel | 0 offscreen groups, for each identity of §1's table | `an_identity_filter_opens_no_group` |
| A read of `paint_effects` on a filtered node | 0 allocations | `harness_a_filtered_nodes_effects_read_allocates_nothing` |
| A patch of a node that states all four effects | as many allocations as a patch of its opacity alone, an image filter with a moved transform stage apart (§1) | `a_patch_of_four_effects_allocates_as_one_effect_does` |
| A repaint inside a mask | damage inside the mask's box, and the pixels of a full frame | `a_repaint_inside_a_mask_damages_the_masks_box_alone`, `a_repaint_inside_a_mask_presents_the_pixels_of_a_full_frame` |
| A partial frame beside a clipped tint that colours transparent pixels | stays partial, and presents the pixels of a full frame | `damage_beside_a_clipped_tint_stays_partial`, `a_partial_frame_beside_a_tint_matches_a_full_frame` |
| A partial frame beside a clipped blur whose tile mode is not `Decal`, and an icon that moves under one | stays partial; the pixels of a full frame | `damage_beside_a_clipped_tiled_blur_stays_partial`, `a_moved_icon_under_a_clamp_blur_leaves_no_smear` |
| A blur of sigma 4 at device pixel ratio 2 | the pixels of a blur of sigma 8 over the same scene authored at twice the size at ratio 1 | `a_kernel_is_drawn_by_its_lengths_under_the_map_above_it` |
| A blur with two sigmas under a turn, and a blur under a shear | the levels of the stated Gaussian, within 3 of 255 on lavapipe, and the pixels of a full frame in a partial one | `a_blur_off_the_device_axes_is_the_stated_gaussian`, `a_box_moved_under_a_turned_streak_leaves_no_edge` |
| A morphology under a turn or a shear | a frame is presented, drawn with the device radii of §5, and 1 diagnostic for the layer over any number of frames | `a_kernel_under_a_shear_takes_the_shear_in`, `a_kernel_that_is_not_exact_is_reported_once_for_its_layer` |
| A filtered row whose halo reaches into a clip its ink misses | painted | `a_blurred_child_outside_a_clip_is_painted_for_its_halo` |
| A column of 500 rows, each under a blur of its own, in a clip that shows 3 | the rows whose reach, grown by the step of its margin, meets the clip are painted and no other; a second paint walks 0 clean rows | `a_blurred_row_far_from_its_clip_is_left_out` |
| A group over a subtree smaller than the clip in force, under a mode that keeps the destination | a target of the subtree's footprint | `a_group_takes_the_footprint_of_its_content_and_a_destructive_one_its_clip` |
| The cost of one group and one mask | the render passes, texture copies and texture creations of the frame, held as counts | `blend_group_frame` under `flui_testing::perf::Baselines` |
| A filter parameter that is NaN or infinite | refused by its type's `try_new` with `NonFiniteParameter`; a literal one in a `const` does not compile; no `f64` or `f32` builds a filter field | `a_filter_parameter_that_is_not_finite_is_refused`, the trybuild cases `a_filter_from_a_raw_float` and `a_const_filter_parameter_that_is_not_finite` |
| An animated filter at a step that is not finite | 0 render objects painted, 0 layers updated; the node keeps the filter of the step before | `an_animated_filter_keeps_its_filter_at_a_step_that_is_not_finite` |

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
pub struct PaintFilter { /* the filter, shared; the pivot: private */ }

impl PaintFilter {
    pub fn color(filter: impl Into<Arc<ColorFilter>>) -> Self;
    pub fn image(filter: impl Into<Arc<ImageFilter>>) -> Self;
    /// The same filter with its transform stages stated about `pivot`, a point of the node's
    /// box.
    #[must_use]
    pub fn about(self, pivot: Offset) -> Self;
}
```

`PaintFilter` has no public field and two constructors, so every value the scene receives went
through them. Neither can fail: a `ColorFilter` or an `ImageFilter` holds no parameter that is
NaN or infinite, since each parameter is a type that refuses one when it is built (§8).
It shares its filter: the object builds the value once, in the setter that
takes the filter, and `paint_effects` clones a reference count, as it does for a path clip and
a track. A coordinate query that builds the value to read `transform` allocates nothing.

A filter lowers to `ColorFilterLayer` or `ImageFilterLayer` at the node's origin, with a zero
layer offset. `RenderColorFiltered` and `RenderImageFiltered` are proxies whose `paint_effects`
returns the field. An update that changes the filter's value reports
`COMPOSITED_LAYER_UPDATE`. An update that adds or removes the field (`enabled`) reports `PAINT`,
since the layer count changes, and so does a change from a colour filter to an image filter,
which the walk's layer-kind compare refuses to patch.

A node can now state four effects. The walk's inline storage for a node's effects
(`own_effects`, `EffectSlots::indices`, the patch arm's `fresh`) holds four, so a patch of a
node with all four stays off the heap. The layer shares the object's filter, so no patch copies one:
only an image filter with a transform stage, on a node painted away from its boundary's origin or with
a pivot of its own, is built again with that stage moved, one allocation a patch and one more for the
stage list of a composition.

**A value that changes no pixel keeps its layer and opens no group.** The layer stays in the
scene, so an animation through that value changes no structure. Whether a filter changes
nothing is one function of the filter, in `flui-painting`, beside
`modifies_transparent_black`:

```rust
// crates/flui-painting/src/paint/image.rs, crates/flui-painting/src/paint/effects.rs
impl ColorFilter { pub fn is_identity(&self) -> bool; }
impl ImageFilter { pub fn is_identity(&self) -> bool; }
```

| Value | Identity |
|---|---|
| `ColorFilter::Matrix` | the identity matrix (the one filter for which `ColorFilterLayer` had such a test) |
| `ColorFilter::Mode` | a mode and a colour that return the destination: a transparent colour under a mode that keeps the destination under a transparent source, and `Dst` |
| `ColorFilter::ModeThenMatrix` | its blend and its matrix both identities |
| The two gamma filters | never |
| `ImageFilter::Blur` | both sigmas zero with `TileMode::Decal`: a blur of any other mode extends its input past the edges at a sigma of zero too |
| `ImageFilter::Dilate`, `Erode` | a zero radius |
| `ImageFilter::Matrix`, `ColorAdjust` | the identity matrix, the neutral adjustment |
| `ImageFilter::Transform` | the identity map, read by the nearest pixel or bilinearly: a bicubic read weighs the pixels around one it lands on |
| `ImageFilter::Compose` | every stage an identity |
| `ImageFilter::ColorLut` | never: a table is not compared against the identity ramp, so an identity table opens a group |
| `ImageFilter::Program` | never: what a program draws is not known without running it |

`enter_layer` and `exit_layer` guard both filter layers with it. The offset a layer pushes stays
outside the guard, as it does for an opacity layer.

### §2 The order is the group composite, the clip, the filter, the transform

Outermost first. With `C` what the node and its children paint in the node's own space, the
node shows `composite(backdrop, alpha × clip(filter(C)), mode)`.

- **The transform is innermost**, as today: the clip, the filter and the composite are stated
  in the node's own space, and the transform maps the children into it.
- **The filter is inside the clip.** The clip cuts the filter's output: a blur does not spill
  past the node's clip, and a filter that gives colour to transparent pixels
  (`modifies_transparent_black`, a `Mode` filter with `SrcOver`) fills the clip and no more. The
  scene already has the rule that makes this the footprint's bound: "a clip over a scope with a
  kernel bounds it by the clip, its kernel spent" (ADR-0304 §4). Such a tint owes no damage
  closure (§6), where `main` gives it one with no bound. A node that wants the blur to spill
  puts the filter on a parent node.
- **The composite is outermost.** A group alpha fades the finished picture, and it does not
  commute with a filter that adds an offset or blends a colour. The blend mode is the one step
  that reads what is behind the node, so nothing of the node can sit outside it.
- **A node that needs another order uses a child node**, as today. The fields are never
  reordered.

A destructive mode on a node's composite (§3) changes the whole region the clips above the node
allow (ADR-0102 §6). The node's own clip is inside the composite and does not bound it.

The order is one saved layer's for the composite, the clip and a colour filter: the filter
chain runs on the group, the clip is applied to the finished group, then the alpha and the mode
(`save_layer_impl`). An image filter is not a member of that layer. A saved layer takes a chain
of colour filters or one image filter (`LayerFilters`), an image filter's layer is saved at
alpha 1 and source-over (`save_layer_with_image_filter`), and its restore carries neither
(`RestoreOutcome::ImageFiltered`). A node with an alpha and an image filter is two groups, the
filter's inside the composite's, and this record does not fold them.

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

### §3 The group composite is one value with one owner

```rust
// crates/flui-layer/src/layer/opacity.rs
/// How a group is composited into the target under it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupComposite { /* alpha, blend, isolated: private */ }

impl GroupComposite {
    /// `PaintOpacity::new`'s mapping on `main`: NaN and a negative alpha are 0, positive
    /// infinity and an alpha above 1 are 1, and both zero signs are positive zero.
    pub const fn new(alpha: f64, blend: BlendMode) -> Self;
    #[must_use]
    pub const fn isolated(self) -> Self;
    pub const fn alpha(self) -> f64;
    pub const fn blend(self) -> BlendMode;

    /// Drawing the content straight into the target gives the same pixels: alpha 1,
    /// source-over, not isolated.
    pub const fn is_identity(self) -> bool;
    /// The group shows nothing and leaves the target as it is, whatever it holds: alpha 0
    /// under a mode that keeps the destination under a transparent source.
    pub const fn is_hidden(self) -> bool;
    /// The content reaches the target with the pixels it was drawn with: alpha 1 and
    /// source-over, isolated or not.
    pub const fn draws_as_recorded(self) -> bool;
    /// The composite can change a pixel the content did not ink: the mode does not keep the
    /// destination under a transparent source.
    pub const fn reaches_past_its_content(self) -> bool;
    /// The alpha the content is seen at: `alpha`, or 0 under a mode that shows no colour of
    /// its source (`Clear`, `Dst`, `DstIn`, `DstOut`).
    pub const fn shown_alpha(self) -> f64;
}

impl OpacityLayer {
    pub fn group(composite: GroupComposite, offset: Offset<f64>) -> Self;
    pub fn composite(&self) -> GroupComposite;
    /// The composite with a tracked alpha sampled at `at` (ADR-0439 §2).
    pub fn composite_at(&self, at: TrackTime) -> GroupComposite;
}

// crates/flui-rendering/src/traits/paint_effects.rs
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PaintOpacity { /* a GroupComposite: private */ }

impl PaintOpacity {
    pub const fn new(alpha: f64) -> Self;        // source-over, as today
    #[must_use]
    pub const fn with_blend(self, mode: BlendMode) -> Self;
    #[must_use]
    pub const fn isolated(self) -> Self;
    pub const fn alpha(self) -> f64;
    pub const fn composite(self) -> GroupComposite;
}
```

A node's group is drawn once and composited once, with its alpha and its mode. The two are not
ordered against each other, so a half-transparent multiply group is one offscreen target. A
blend inside an opacity would blend with the empty target of the opacity group, and an opacity
inside a blend would cost a second target.

No layer kind is added. `OpacityLayer` already holds the alpha and the mode, the engine already
composites both in one pass, and the scene already knows that a mode which does not keep the
destination under a transparent source reaches every pixel the clips allow. The layer gains the
isolation: a group at alpha 1 and source-over that is still drawn into a target of its own.

**Isolation has one owner, the layer.** The engine's `SavedLayer::force_isolation`
(`crates/flui-engine/src/record/command_ir.rs`) and
`LayerCompositor::force_current_layer_isolation` (`layers/compositor.rs`), which sets it, are
deleted, and the shader mask's group is saved with an
isolated composite. `composites` takes the `GroupComposite` in place of an alpha and a mode, so
the three decisions the engine makes from it read the isolation at the time they are made:

- `save_layer_impl` computes `changes_nothing` from `composites` when it saves the layer. An
  isolated group is not inert there, so it folds the inherited coverage and the damage scissor
  into its composite clip, as every other group that composites does. On `main` a flag set
  after the save cannot reach this decision, and the shader mask is sound only because it also
  carries a clip.
- `LayerCompositor::pop_layer` composites when `composites` says so, with no second flag.
- `try_elide_opacity_segment` takes the composite and refuses an isolated one: a group is
  isolated because something inside it reads the group's own target.

**Every reader of a composite calls `GroupComposite`.** The copies on `main` and what each
becomes:

| Copy | Becomes |
|---|---|
| `PaintContext::with_opacity` skips the scope when `alpha() == 1.0`, so a `DstIn` scope at alpha 1 would record nothing | `opacity.composite().is_identity()` |
| `opacity_is_identity` (`layer_scope.rs`), read by `enter_layer` and `exit_layer` | deleted. Both read `layer.composite_at(tick).is_identity()`, the sampled alpha of a tracked layer included |
| `composites` (`compositor.rs`), and through it `save_layer_impl` and `pop_layer` | takes the `GroupComposite` |
| The contrast audit's `alpha() >= 1.0 && blend() == SrcOver` (`audit/backdrop.rs`) | `!composite.draws_as_recorded()` marks the group's children unresolved. An isolated group at alpha 1 and source-over marks nothing: its target is composited as drawn, so text in it has the backdrop it would have without the group. A group whose composite reaches past its content also pushes `UnresolvedEffect` over all its clips allow: text in a mask's content (§4) is not checked, since the mask's group changes it after it is drawn; under any other mode the marks of what the group draws say where |
| `Layer`'s `Inspect` prints an opacity layer's `alpha`, `blend` and `offset` (`crates/flui-layer/src/inspect.rs`) | prints `isolated` beside them, so two trees that differ in an isolation do not print alike |
| The `effects` and `skip_paint` hooks of `RenderOpacity` compare the alpha with 0 and 1 | `is_identity()` and `is_hidden()` of the composite they would state |
| `PaintedChild` records a scope's `alpha()` (`paint.rs`), and `presented_nodes` multiplies a node's own `alpha()` | `shown_alpha()` in both |
| `OpacityLayer::is_opaque`, with no caller outside its documentation | deleted |
| `own_effect_layers` and `scope_layer` build `OpacityLayer::with_offset(alpha, …)` and drop the mode | `OpacityLayer::group(opacity.composite(), …)` |
| `unit_alpha` (`flui-layer`) shows a subtree whose alpha is not a number, and `PaintOpacity::new` hides it | `GroupComposite::new` is the one normalisation, and it hides (§8) |
| The differ and the scene's links test `blend().keeps_destination_under_transparent_source()` on the layer | `composite().reaches_past_its_content()` |

**When a node is skipped.** `skip_paint` is `is_hidden()` of the composite the node would
state. A group at alpha 0 under a mode that does not keep the destination is not hidden: it is
painted and composited, and an empty `DstIn` group erases what is under it. The scene never
drops a group for being empty or transparent. That rule has one owner, the engine's restore: a
group with no content composites nothing only when its mode keeps the destination under a
transparent source and no filter of it colours transparent pixels (`RestoreOutcome::Empty`,
`LayerCompositor::pop_layer`), which is the code on `main`.

**The ends of the range.** The update-only path serves a change between two values at which
the node is painted and states the field. A producer chooses what it states at an end:

- `RenderOpacity` states no field at alpha 1 and is skipped at alpha 0. A crossing of either end
  is a `PAINT`, which its configuration reports today (`Fade::change`). This record does not change it.
- `RenderBlendGroup` states its composite at every alpha and mode. A change of the alpha or
  the mode is `COMPOSITED_LAYER_UPDATE`, except a change into or out of `is_hidden()`, which is
  a `PAINT`: a skipped node recorded nothing to patch.
- A filter producer keeps its field at an identity value (§1). No filter value hides its
  node (§8).

A patch that takes an effect to another class or step of reach is refused by the walk, whatever the
setter reported (§6).

**What a blend reads.** A group is composited into the target it is drawn in: the surface, or
the nearest group above it that the engine draws into a target of its own. A `Multiply` group
inside a node at alpha 0.5, inside a filter, or inside an isolated group multiplies with what
that group holds and not with the page, as an element inside a stacking context in CSS
(Compositing and Blending Level 1, §3.2) and a layer inside a `saveLayer` in Flutter. Two
nested `DstIn` groups over an opaque picture erase the page: the inner one composites into the
outer one's empty target and leaves it empty (the `dstin_depth2` rows of §7's bench assert
it). The same group inside a node at alpha 1 and source-over reads the page, since that node
has no target: a fade that ends at alpha 1 changes what a blend inside it reads. A parent that
fades a blending child states `PaintOpacity::new(alpha).isolated()`, and its group holds at
alpha 1.

`RenderBlendGroup` is a proxy whose `paint_effects` returns the composite. It isolates in every mode, so
what is inside it never blends with what is behind it, and a group in `SrcOver` at alpha 1 is the way to
isolate a subtree and nothing else, as `isolation: isolate` is in CSS. With no child it states no group:
one in a mode that erases would take the clip in force with nothing in it. A hidden group is still hit and
is not published to semantics, as under `RenderOpacity`.

### §4 A mask is a clip and two groups, opened in its paint

`RenderMask` has two children, the content first. It states no effect of its own. Its `paint`
opens three scopes: a hard-edged clip to its box, inside it an isolated group
(`PaintOpacity::new(1.0).isolated()`), and inside that the content and then the mask child in
`ctx.with_opacity(PaintOpacity::new(1.0).with_blend(BlendMode::DstIn), …)`. The content is
multiplied by the mask's alpha inside the isolated group, and the group is composited
source-over.

The clip is the mask's bound in every reader, with no rule of its own:

- The paint walk closes a fragment clip over the reach inside it (`ScopeReach::Clipped`), so a
  masked row outside a list's clip is left out like any other row.
- The scene maps the `DstIn` group's `Link::Everywhere` out to the clip's `Link::Clip`, which
  `Scope::through`, `map_out_spread` and the chain above a node each already cut by.
- The engine draws the outer group into a target of what it holds, which with the `DstIn` group inside
  it is the box, and the inner one into a target of the box (§7).

The mask clips to its box: content and mask ink outside it are not shown. CSS clips a masked
element to its mask painting area (`mask-clip`, initial value `border-box`, CSS Masking
Level 1), and Flutter's `ShaderMask` to its rect.

The mask child is laid out tight at the content's size. It is painted, and it is neither hit
nor published to semantics. A mask hides pixels and not hits: hit testing is the content's
geometry. An empty mask child hides the content, by §3's rule for an empty `DstIn` group. The
mask child is drawn at a shown alpha of 0 (§3), so the presented nodes report it and its
subtree as not shown.

A mask is not a field: a field is a value pure in the object and its size, and a mask is a
subtree that paints. It has no parameter to animate, so it needs no update-only path.

### §5 A filter is a function of the size, and its lengths are the node's

`paint_effects(size)` is the only input, and it is the one place a size reaches the value. An
object whose filter is stated about a point of its box keeps the `PaintFilter` it built in its
setter and an `Alignment`, and `paint_effects` returns `filter.clone().about(pivot)` with the
pivot the alignment gives for `size`: a reference count and an `Offset`, no allocation and no
value cached from a size that a later layout could leave stale. The value has no paint offset.
The lowering moves the filter's transform stages to the node's origin and the pivot with
`ImageFilter::try_translated`, the function the backdrop filter's lowering calls, so a filter
stated about a point of the box stays about that point wherever the box is painted. No closure
reaches `paint_effects`.

A sigma and a radius are lengths in the node's own space, as its clip is. One function maps
them to the device, in `flui-painting`, beside `BlurAxis::reach`, which the engine and the
scene already share:

```rust
// crates/flui-painting/src/paint/device_kernel.rs
/// A kernel on the device axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceKernel { /* the two lengths, their correlation, exact: private */ }

impl DeviceKernel {
    /// The sigma, or the radius, along the device's x axis and along its y axis.
    pub const fn lengths(self) -> [f64; 2];
    /// How a blur's two axes go together: its covariance over the product of its sigmas.
    pub const fn correlation(self) -> f64;
    /// Whether the two lengths alone are the stated kernel under the map.
    pub const fn is_exact(self) -> bool;
}

impl ImageFilter {
    /// The kernel of a blur stated as `sigma` in a space `map` takes to the surface.
    pub fn device_sigma(sigma: [FilterLength; 2], map: &Matrix4) -> DeviceKernel;
    /// The same for a morphology's radius.
    pub fn device_radius(radius: FilterLength, map: &Matrix4) -> DeviceKernel;
}
```

- **Each axis has its own scale.** Let `M = [[a, b], [c, d]]` be the linear part of the map, so
  that a step `(x, y)` of the filter's space is the step `(a·x + b·y, c·x + d·y)` on the
  device. The blur's covariance on the device is `Σ = M · diag(σx², σy²) · Mᵀ`, and the device
  sigmas are the roots of its diagonal: `√(a²·σx² + b²·σy²)` along x and `√(c²·σx² + d²·σy²)`
  along y. Under a map that keeps the axes that is `(σx·|a|, σy·|d|)`, and under a quarter turn
  `(σy·|b|, σx·|c|)`. A sigma of 4 under `scale(3, 1)` is 12 device pixels across and 4 down. Nothing takes
  the larger scale for both. A morphology's square of radius `r` maps to a parallelogram, and
  its device radii are the half sides of the box around it, `r·(|a| + |b|)` and
  `r·(|c| + |d|)`.
- **The two lengths are the kernel where the device axes hold it.** For a blur that is where the
  off-diagonal term of `Σ`, `a·c·σx² + b·d·σy²`, is zero within roundoff: under a map that
  keeps the axes or quarter-turns them, and for a blur with one sigma under any turn of an even
  scale, which `main`'s backdrop blur draws (ADR-0468). For a morphology it is a map that keeps the
  axes or quarter-turns them.
- **A blur the axes do not hold is drawn along an axis and an oblique line.** That is a blur with two
  sigmas under a turn, and any blur under a shear or under an uneven scale that is then turned. A
  Gaussian of covariance `[[A, B], [B, D]]` is one along x of variance `A - B²/D` after one along the
  line `(B/D, 1)`, whose variance down y is `D`, or the same with the axes exchanged (Geusebroek,
  Smeulders and van de Weijer, "Fast anisotropic Gauss filtering", IEEE Transactions on Image
  Processing 12(8), 2003). `BlurKernel::of` splits it so, with the line along the axis of the greater
  variance, where it moves at most a texel aside for each it takes:
  - *Halvings.* An axis is halved as often as a blur of `σ · √(1 - ρ²)` is, `ρ` the correlation: the
    deviation at one place of the other axis, since what lies along the kernel stays sharp across it. A
    long kernel is halved further, while the halvings of each axis soften it across by at most 1/48 of its
    length, which is a pixel for a streak of sigma 48. Without that every pass of a wide streak ran
    at full size, and one over a window of 3840 by 2160 took the whole sampling budget of a frame.
    A streak of sigma 60 by 1 turned by an eighth is drawn with 1.6 across it, up to 14 levels of 255 from
    the stated edge; one of 60 by 6 is within three.
  - *Passes of the line.* A pass weighs five places on each side, each by one bilinear fetch. The first
    draws a sigma of up to 5/3 texels over neighbouring texels, and each later one makes the blur before
    it at most 3.05 times wider, over places up to 1.75 of that blur's sigma apart, whose sum is a
    Gaussian within a third of a percent. Four passes hold the greatest sigma (`BlurLine::MAX_STEPS`).
  - *What a fetch between texels adds.* It blurs by `f · (1 - f)` texels² for a share `f` past a texel.
    The line and the Gaussian beside it are narrowed by the sum of that, so the drawn covariance is the
    stated one (`the_passes_of_a_kernel_draw_its_covariance`). A streak thinner than its fetches is drawn
    as thin as they are, about a pixel.
  - *Its cost* is at most 55 fetches a pixel, for a streak of sigma 16 to 48, against 8 for a blur the axes
    hold. Two such layers over the whole of a 3840 by 2160 window fit the sampling budget of a frame
    (`a_streak_costs_at_most_half_a_frames_sampling`), and a frame of three is refused.
  - *Its reach* is `BlurKernel::reach`, a bound on what the passes read: `8.25 · σ + 8` pixels
    along each axis, rounded up (`a_kernel_reads_within_its_reach`). What the passes read past five sigma
    weighs under a level of 255, so §6's stored bound stays at five.
  - A correlation under 1/512 is drawn along the axes alone.
- **A morphology the axes do not hold is drawn by the box around it, and the frame is drawn** (option
  11): the formulas above under a turn that is not a quarter turn, or a shear. The box holds every pixel
  the stated parallelogram reaches, and more towards its corners. `DeviceKernel::is_exact` answers
  false for it.
- **No filter is refused for its kernel under a transform.** Before this record a `Compose` chain on a
  layer and any backdrop filter were left out of the frame for a kernel a `Transform` step or the
  backdrop's transform moves off the device axes (ADR-0468 §1). That refusal is deleted.
- **A zoom refuses no kernel for its length.** A sigma that scales with its content passes, under a zoom,
  any size a texture has: a blur of 40 at a zoom of 20 is one of 800 device pixels. It is drawn at the
  greatest a pass draws, 540 (`BlurAxis::MAX_SIGMA`, ADR-0506 §1). A chain of kernels can still read more
  of its content than any texture holds, which refused the whole frame. Along an axis where it does, and
  along no other, the frame of the passes is cut to the texels a texture holds around what the viewport
  shows of them, and a kernel reads past the cut what it reads past its content
  (`painter::filter_demand`, `content_that_fits_a_texture_is_not_cut`,
  `a_subtrees_blur_past_what_a_texture_holds_is_drawn`). Under a texture of 8192 the cut leaves 2176
  pixels on each side of a viewport of 3840, four of the greatest sigma. The nearer the viewport comes to
  the greatest texture the less is left: a wide blur of content that runs past the viewport then fades
  towards its edge, a morphology or a program can miss a texel past the cut, and a blur that repeats its
  input repeats what the frame holds of it. Neither the content nor a clip nor the damage
  moves the cut (`a_part_of_the_viewport_is_cut_where_all_of_it_is`); a partial frame that reads little
  enough is drawn without one. What the transform steps show of the whole viewport is no kernel's reach:
  the cut never enters it (`a_cut_leaves_what_a_transform_shows`), and where it alone is more than a
  texture holds the frame is refused (`a_shrink_of_more_than_a_texture_is_refused`). What a chain costs is
  bounded as before, by the frame's sampling budget.
- **The bound covers the drawn kernel with no rule for a turn.** `√(p² + q²) ≤ |p| + |q|`, so
  the device sigma along x is at most `|a|·σx + |b|·σy`, the half side of the box around the
  mapped rectangle of the local sigmas, and the same holds along y. §6's stored bound grows a
  rect by a multiple of the local sigmas and maps it, so it covers the drawn kernel under any
  affine map, exact or not. A morphology's device radii are that half side exactly.
- **Said once for a layer.** The engine reports a filter layer with a morphology it draws by the box
  around it, at `tracing::debug!`, with the layer's address, the stated radius and the drawn
  ones. It keeps, for a surface, the addresses (`EntryAddress`) it has reported. A layer is
  reported when its address joins the set, and the address joins before the event is emitted,
  since a subscriber is user code. The address leaves when the layer is drawn exactly, or when
  the presented version holds no filter layer at it, which the engine tests for each member on
  each frame. The set holds no more than the scene's filter layers, and it is empty in a scene
  with no turned or sheared morphology. One that stays under a shear for a thousand frames is
  reported once, and a repaint that moves the layer to another entry of its node reports it
  again.
- **A program's reach is a length of the node too** (ADR-0467 §2), and it is not a kernel: what a
  program reads lies in a rectangle of two half sides, which the map takes to a parallelogram. The
  half sides of the box around that are its device reach (`Reach::mapped_device_reach`), beside the
  function of the kernels.
- **A perspective never reaches the function.** A transform layer with a perspective row draws
  its subtree into a flat target under the affine transform outside the layer and resamples
  that target (ADR-0437 §2). The map at a filter inside it is affine, and the blur is drawn
  flat and projected with its content. A map with a cell that is not finite is a geometry fault
  of the layer or list that set it, which is left out of the frame with what draws under it
  (ADR-0463 §2), and is no rule of this record.
- **Three callers, no other formula.** The engine's `push_image_filter` and the backdrop's
  `filter_chain::lower` take their device kernel from it, with the map the painter holds. The scene's
  `kernel_reach` (`closure.rs`), which its backdrop closure and its footprint call, takes the reach of
  a filter under a chain as `BlurKernel::reach` of it. The backdrop closure takes the larger of the two
  axes for both.
- **Nothing stores a device length.** The engine reads the live map on each frame, and the
  scene reads the chain it is mapping through. §6 says what a stored bound holds instead.

A morphology under an uneven scale has a radius for each device axis: the horizontal pass of
`ImageFilterPass::Morph` reads the first and its vertical pass the second.

Skia separates the same two spaces in types: filter parameters "such as blur sigma" are
`ParameterSpace` and are mapped into `LayerSpace` before a filter is evaluated
(`src/core/SkImageFilterTypes.h:101-168`), and Flutter maps the filter through the matrix
(`flow/layers/image_filter_layer.cc:94-95`). Skia then draws a turned kernel by rastering the
content in a layer space the filter is axis-aligned in and resampling the result, which §6's
whole-pixel rule refuses. The oblique line draws the same kernel on the device's own pixels.

### §6 Reach, bounds and damage have one answer each

A filter effect adds no bounds rule of its own. Three readers ask how far an effect reaches,
at three precisions, and each is answered from the layer.

**How far a filter reaches, in its own space.** One function of `flui-painting` states the
bound the walk and the scene grow by, beside `BlurAxis::reach`:

```rust
// crates/flui-painting/src/paint/local_reach.rs
/// How far a filter draws past its input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalReach { /* the two lengths, the pixels, the magnification: private */ }

impl LocalReach {
    /// The length along x and along y, in the filter's own space.
    pub const fn lengths(self) -> [f64; 2];
    /// The device pixels its stages add past those lengths, which no map above it scales.
    pub const fn pixels(self) -> f64;
    /// The factor its magnifiers scale what they take by, the reach the input already has included.
    pub const fn magnification(self) -> f64;
    /// The step the reach is on.
    pub fn step(self) -> ReachStep;
}

/// A bound of a [`LocalReach`] on every side under any turn, kept in steps so that an animated
/// length seldom leaves the one it is on: the sum of the two lengths and the pixels, each rounded up
/// to a power of two, the sum to 16 at least.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReachStep { /* the length, the pixels: private */ }

impl ReachStep {
    /// The bound in the filter's units, where a device pixel is `edge` of them: the length and two
    /// of `edge` for each of the pixels.
    pub fn margin(self, edge: f64) -> f64;
}

impl ImageFilter {
    pub const BLUR_REACH_PER_SIGMA: f64 = 5.0;
    /// `None` for a filter no length bounds: one with a transform stage that is not a uniform
    /// scale, or with a blur whose tile mode is not `Decal`.
    pub fn local_reach(&self) -> Option<LocalReach>;
}
```

It folds the stages in the order they run, over the lengths `(x, y)`, the pixels `p` and the
scale `m` of the magnifiers so far, which the lengths of a later kernel are scaled by (ADR-0468 §1):

| Stage | Lengths | Pixels |
|---|---|---|
| `Blur` with `TileMode::Decal` | `(x + 5·m·σx, y + 5·m·σy)` | `p + 1` |
| `Dilate`, `Erode` | `(x + m·r, y + m·r)` | `p + 1` |
| `Matrix`, `ColorAdjust`, `ColorLut` | as they were | as they were |
| `Program` | as they were | `p + 1` |
| `Transform` that scales both axes by one `k` above zero, read with a sampling that reaches `s` source pixels | `(k·x, k·y)`, and `m` becomes `k·m` | `k·(p + 1 + s) + 1` |
| Any other `Transform`, and `Blur` with `Clamp`, `Repeat` or `Mirror` | none | none |

A `Compose` is its stages. A program draws inside the device box around its input (ADR-0467 §2,
`fs_filter` in `fragment_program_host.wgsl`), so it adds no length: how far it reads is its closure's.
Under a turn that box holds pixels the input's own box does not, which is what its pixel says: a clip
over a scope with a kernel bounds the scope by itself, and not by what it shares with the input's box
(ADR-0304 §4). On `main` a program adds no kernel. A clip that misses its input's box, between it and
a turn, leaves of a bound that is stored a strip of the clip (ADR-0517), and
nothing where the whole chain is known, while the program draws over more of the clip than that.

The renderer's reach is not linear in the sigma: it is `2^h · r + 3 · (2^h - 1)` device pixels for
the `h` halvings and the `r` texels of kernel `BlurAxis` gives it (ADR-0506 §4). For a `Decal`
blur it is at most `BLUR_REACH_PER_SIGMA · σ + 1` device pixels on each axis, the pixel for a sigma under
one, whose kernel is rounded up to whole pixels. A blur with an oblique line reads further, up to
`BlurKernel::reach`, and what it reads past the linear bound weighs under a level of 255 (§5). A
morphology reaches its radius, rounded up, at most `MAX_MORPHOLOGY_RADIUS`.

**The tile mode decides whether a length bounds a blur.** For a blur of any other tile mode
the engine takes the whole region asked of the filter as its output (`queue_image_filter`,
`crates/flui-engine/src/painter/image_filter.rs`): a `Clamp` blur smears its edge pixels to the
clips, whatever steps stand before it and after it, wherever the content lies within 2^24 pixels
(`a_clamped_blur_fills_the_viewport_however_far_its_content_is`; [the rest](../gaps.md#a-clamped-blur-over-content-224-pixels-away-draws-nothing)),
and a `Repeat` or `Mirror` one tiles its input across them. `main`'s scene gives such a
blur an infinite growth (`kernel_reach`, `crates/flui-layer/src/damage/closure.rs`),
while `ImageFilter::modifies_transparent_black` answers false for every blur. So a tiled blur
has no local reach. One whose input is transparent draws nothing, so its class below is `Moved`.

**The paint walk's cull (ADR-0490).** The walk leaves out a child whose kept reach its clips
hide, and it knows a node's effects only by what a composited-layer update cannot change. An
effect answers the walk with one function:

```rust
// crates/flui-layer/src/layer/effect.rs
/// What an effect layer does with the ink drawn inside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EffectReach {
    /// Shows it where it is.
    Ink,
    /// Shows it within this reach of the box around it, and any of it may tell in any pixel
    /// there.
    Near(LocalReach),
    /// Shows it where this function does not bound: where a map puts it, over the device box
    /// around it, or across all its clips show.
    Moved,
    /// Changes every pixel the clips above it allow, with or without ink.
    Everywhere,
}

impl Layer {
    pub fn effect_reach(&self) -> EffectReach;
}
```

The classes widen in that order. A layer's class is the widest of what it holds, and an image
filter's is the widest of its stages', a `Near` one with the filter's `local_reach`:

| Layer or stage | Class |
|---|---|
| A clip. An opacity group whose composite does not reach past its content. A colour filter that keeps transparent black. A `Matrix`, `ColorAdjust` or `ColorLut` stage that keeps it. A leader, an annotated region | `Ink` |
| A `Blur` stage with `TileMode::Decal`. A `Dilate` or `Erode` stage | `Near` |
| A transform, at rest or on a track. A follower. Any layer with an offset of its own. A `Transform` stage. A `Blur` stage with `Clamp`, `Repeat` or `Mirror`. A `Program` stage, which reads its input from up to 256 units away and fills the device box around all of it | `Moved` |
| A colour filter, or a `Matrix`, `ColorAdjust` or `ColorLut` stage, that colours transparent black. An opacity group whose composite reaches past its content. A shader mask, a backdrop filter, a mesh surface | `Everywhere` |

It is the coarse form of the links the scene builds for the same layer
(`Geometry::effect_links`). Every kind of link has its class, and a layer's class is the
widest among its links:

| Link | Built for | Class |
|---|---|---|
| None, or `Clip` alone | A layer that adds no map and no reach, a clip | `Ink` |
| `Filter`, of a filter with no transform stage, no program and no tiled blur | An image filter | `Near` where it has a kernel, else `Ink` |
| `Translate` | A layer's own offset | `Moved` |
| `Matrix`, `Resolved` | A transform, a follower that resolves | `Moved` |
| `Hidden` | A follower that resolves to nothing | `Moved`, the layer's class for its other answer: a hidden follower shows nothing, which every class covers |
| `Filter`, of a filter with a transform stage, a program or a tiled blur | An image filter | `Moved` |
| `Everywhere` | A transform on a track | `Moved`: the link says that nothing bounds where the ink goes, and a transform of no ink shows nothing |
| `Everywhere` | A filter that colours transparent black, a composite that reaches past its content, a shader mask or backdrop filter with no bounds | `Everywhere` |
| `Extent` | A shader mask or backdrop filter with bounds | `Everywhere`: the effect changes its rect with or without ink, and the function keeps no rect |
| `Clip` and `Extent` of one viewport | A mesh surface | `Everywhere`: it writes its whole viewport |

The walk builds a node's own layers with a zero offset, so no node is `Moved` for an offset.
It pins the scopes that build a shader mask, a backdrop filter, a leader, a follower, an
annotated region and a mesh surface (`ScopeReach::Pinned`), so their class decides no cull.
The table states them so that the function is total and one test compares every layer kind.

`FragmentReach` takes the class of the node's own effects where `main` takes whether the node
has a transform of its own. It decides three things: the cull the node's content is painted
under, the reach the walk returns, and what of the node shows under the cull above it
(`Walked::shown`), by which a parent leaves it out:

| Class | The cull inside | The reach | What shows |
|---|---|---|---|
| `Ink` | the cull above | the ink's | its parts, each judged where it was drawn |
| `Near` | open | the ink's, grown by the margin below (`Reach::grown`) | that grown reach, as one part, where it reaches the cull above |
| `Moved` | open | `Reach::transformed`: `Unbounded` for a node that inked, nothing for one that did not | every part, wherever it is |
| `Everywhere` | open | `Unbounded`, with or without ink: an empty group of a mode that erases still erases | the node, with or without ink, unless the cull above is `Shut` |

- **"Open" is `Cull::under_transform`.** A child whose ink a clip hides can show inside that
  clip once a blur spreads it or a transform moves it, and a program reads it. Where the cull
  above is `Shut` no clip leaves room for anything, whatever an effect does, so it stays `Shut`
  below. A tint that fills its clip needs less than an open cull, and one rule for every class
  above `Ink` keeps the walk's cull a single compare. A clip's edge is the same under each of
  them (ADR-0539).
- **A node under a `Near` effect is one part.** ADR-0490 §3 judges a subtree by its parts, since
  the box around two runs on either side of a clip lies in the clip where neither run does. A
  filter draws one group over one box, so for it the whole is the part. The answer still does
  not depend on how the reach was learned: the box a measure answers holds the one a paint
  answers, so what the measured one hides the painted one does, and a node whose measured box
  shows is painted and judged by that paint.
- **The margin bounds a subtree a measure answers for** (`Walked::measurable`). Under the open
  cull a repaint boundary inside the node is slotted, and a content that slotted one is not
  returned to the mark before it (`FragmentComposer::leave_out`). So a node that holds a
  boundary, or anything else only a paint answers for, has the row of `Moved` in place of its
  own and stays in the content, as under a transform. The entry of `docs/gaps.md` for that case
  ([gaps.md](../gaps.md#a-hidden-row-that-holds-a-repaint-boundary-or-a-transform-is-painted-to-learn-its-reach))
  holds the filtered row too. `Reach::Pinned` stays pinned under every
  class.
- **A fragment scope answers the same way.** `ScopeReach::of` gives an opacity scope whose
  composite reaches past its content an arm of its own: the cull inside is the cull outside,
  the reach outside is `Unbounded` and the scope shows, whatever it inked, until a clip scope
  closes over it (§4).

**What a patch may change under the walk.** A composited-layer update replaces an effect
without a paint, and the last paint read the class of the node's effects, and the step of a `Near`
one, for three answers: which children the cull left out below the node, where the runs below it
were cut into chunks (ADR-0490 §2), and how far the node was held to reach, which the kept reach of
every node above it and the record of its boundary (`BoundaryRecord::reach`, ADR-0490 §6) hold. So a
patch changes neither.

- **The paint keeps what it read beside the layers it built.** `EffectSlots` holds the widest class
  of the node's own effects, with the `ReachStep` of a `Near` one. The patch arm asks the fresh
  effects the same question. Another answer is refused, in either direction, as another layer kind
  is, and the boundary is painted. The refusal is the walk's, so no setter has to know the line.
- **An update is settled as a patch or a paint before any boundary is served.** The pass asks each
  queued update for its patch first, holds the patches for the serve, and counts a boundary whose
  patch was refused among those it repaints. On `main` the patch is asked for when the boundary is
  served, deepest first, so a boundary below a refused one was already patched alone, and the paint
  that follows placed it by the reach its record had before anything under it changed: a halo that
  grew into the clip in that pass, or in an earlier one that marked the record `reach_stale`, was left
  out with it, and no paint was owed to show it again. A refusal known first makes the boundary below
  one the paint reaches (`Way::Slot`), which reads both marks (ADR-0490 §7). The effects of a node whose
  boundary the frame then leaves out are asked for too, a value pure in the object and its committed size.
- **A refused patch is then a paint like any other.** The node owes its own layers, so the paint
  records the chunks below it again (ADR-0490 §2). The boundary's record gets the reach that paint
  returns. Where it is another, the first content above that placed the boundary, or one that holds
  it, under a clip is painted in the next frame, as after any boundary served alone (ADR-0490 §7).
- **What stays patched.** An alpha, a blend mode that keeps the destination, a colour, a clip, a
  matrix, and a track set on a transform (ADR-0439 §2), `Moved` before and after. A sigma patches
  for as long as it stays on its step: a blur that animates from sigma 0 to 40 crosses the steps of
  16, 32, 64, 128 and 256 units and paints its boundary five times, whether it takes 20 frames or
  200, and one that ends at 0 stays `Near`. In a scrolled list each of the five is followed by a
  paint of the list's content, which keeps the chunks of every row that owes none. A blur that pulses
  across a step paints both twice a period.

An update of a node that is left out has no layer to patch, so the boundary repaints, walks down to
the node and decides by the reach that paint returns (ADR-0490 §3): a row whose blur grows until its
halo reaches the clip comes into the content.

**A node that inks under a `Decal` blur of its own has a bounded reach** (option 14). `Near`
grows the ink's reach on every side by `ReachStep::margin` of a clip's edge, one unit (ADR-0539). A row with a
blur of sigma 4, whose two lengths sum to 40 units and whose step is 64, is left out where its ink
lies more than 64 units and three edges from a list's clip: its reach is kept, and a clean
row is not walked. A row nearer than that is painted, since its halo may reach in. Where the step is
past what an `f64` holds, the reach is `Unbounded`.

- **What the margin covers.** The reach is kept in the content's space, and the clips it is
  tested against are in that space too. A map above the content carries both, so the test
  holds on the device when the drawn kernel's device box, mapped back, lies inside the margin.
  Under a map that keeps the axes the box maps back to the two lengths, each on its own axis.
  Under a turn of an even scale `s` a device box with the half sides `p` and `q` maps back
  inside a square of half side `√(p² + q²) / s`, and with §5's device sigmas that is 5 times
  `√(σx² + σy²)`, at most the sum of the two lengths. A morphology's box under an eighth of a
  turn maps back to `2·r`, the sum exactly. At a scale of 1 or more a device pixel maps back inside `√2`
  edges. Below it the pixels a kernel is rounded up to can reach past the margin, by at most one for each
  stage of the chain, which the clip owes nothing (ADR-0539).
- **What it does not cover.** Under a map that shears, §5 draws a morphology by a box wider than the
  stated kernel, and the margin is measured from the stated one. A row whose
  stated kernel misses the clip is left out while the drawn one would reach into it, wherever the
  map stands (ADR-0539) ([gaps.md](../gaps.md#the-engines-limits-its-code-does-not-lift-yet)).

**The scene's footprint (ADR-0304 §4).**

- **One space.** The filter layer sits at the node's origin in its boundary's content, where
  the node's chunks are. The scene maps a bound through the chain once and rounds it outward
  once, at the surface (ADR-0098 §6). No layer is drawn through an integral transform that its
  bounds were not computed with.
- **A filter's links.** `effect_links` pushes `Link::Filter` for an image filter, and
  `Link::Everywhere` after it when the filter colours transparent black, as on `main`. A blur whose
  tile mode is not `Decal`, which `main` leaves to an infinite kernel, needs none: a filter no length
  bounds makes what it takes unbounded, so its footprint is what its clips allow, and nothing where it
  takes nothing.
- **A filter under a chain that ends on the surface** grows what it takes by
  `BlurKernel::reach` of §5's device kernel under the map at that link, on each axis
  (`map_out_spread`, and the chain above a node). The footprint never covers less than the
  renderer draws.
- **A stored bound holds the filter's reach in the filter's own space.** A node does not know
  the scale above it (ADR-0425 §8). At a `Link::Filter` whose filter has a local reach,
  `Scope::through` moves the scope's local rect by the filter's transform stages (`moved`),
  scales the scope's own kernel and the reach of the blurs in it by their magnification, as on
  `main`, then grows the rect by the two lengths, each on its axis, and adds the pixels to the
  kernel. Mapped through any affine chain, the grown rect covers the device reach, by §5's
  inequality: a matrix link scales the reach with the rect, so `Link::Matrix` and
  `map_out_spread` need no kernel rule, and a patched ancestor scale republishes nothing below
  it. The kernel keeps its other members: the pixel of a paragraph and of each moving
  translation (ADR-0425 §3).
- **A magnifier scales the lengths of the kernels before it in the node's space.** `main` folds
  a kernel and a later magnifier in device pixels (`device_spread`), which holds while a layer's
  sigma is device pixels. Once it is the node's, that fold leaves out the scale above the node:
  a blur of 8 and a magnifier of 1.5 at pixel ratio 2 reach 107 device pixels, where it says 53.
  `local_reach` folds the lengths, so the map above scales them.
- **A filter no length bounds has no bound of its own**: one with a transform stage that is not a uniform
  scale, one that holds a tiled blur, and one whose magnifiers leave the range of an `f64`. Its stored
  bound is `Unbounded`, which the nearest clip above it cuts (ADR-0304 §4: "a transform filter that is
  not a uniform scale has no kernel bound inside its boundary").
- **Under a projection** nothing drawn has a bound, a filter as any other content, as on `main`
  (`DamageExtent::transformed`, `Reach::mapped`): the footprint is what the clips above the projection
  allow, and no kernel is scaled through one.
- **What the linear bound costs.** A stored bound over-reports a small blur: 20 logical pixels
  and one device pixel for a sigma of 4, where the renderer draws 15 device pixels at a pixel
  ratio of 1 and 33 at a ratio of 2 (`BlurAxis::reach`). A stored bound decides the cull of a
  clean subtree and the footprint of a placed node, and ADR-0304 §4 lets both over-report. The
  footprint of a changed filter is the exact one above.
- **The clip spends the outset.** With the filter inside the clip (§2), a node that clips has
  a footprint inside its clip.
- **Whole pixels.** A group's target is a rectangle of whole root pixels at a whole-pixel
  origin: the engine's `RootRect`, `AttachmentOrigin` and `TexelRect`
  (`crates/flui-engine/src/pixel_space.rs`) admit nothing else, and only
  `RootRect::in_attachment` converts between them. A group's texels are the surface's pixels.
  Content inside a group lands on the device pixels it would land on without the group, and a
  group is never resampled. The texels a blur halves to are counted from the root's origin, so
  they survive a move by whole pixels (ADR-0506 §3).
- **Motion.** A filtered subtree under a moving translation is carried in whole device pixels
  (ADR-0425 §3), and a viewport lays out at a whole device pixel of its scroll offset
  (ADR-0425 §6), so a blur over scrolled content reads the same texels on every frame of the
  scroll.
- **A changed effect damages its old and new bounds** (ADR-0304 §4). The paint walk does not
  run, and the raster side draws the group again inside the damage.

**The damage closure (ADR-0304 §6).** The engine cuts the composite of every group that
composites by the scissor it inherits, a partial frame's damage, and records the group's
children unscissored (`save_layer_impl` in `crates/flui-engine/src/painter/layer.rs`,
`begin_clip_group` in `crates/flui-engine/src/record/state_stack.rs`). A group writes no pixel
outside the damage. The scene walk draws every chunk whose reach meets the damage
(`SceneVersion::subtree_cull`), so a group's input is whole inside it. A closure is owed only
where a pixel of the output reads the input at another pixel:

- **A filter whose stages each read one pixel has no closure** (option 16): a colour filter,
  and an image filter of `Matrix`, `ColorAdjust` and `ColorLut` stages, whether or not it
  colours transparent pixels. Inside the damage its input is whole and its output is a
  function of that pixel, and outside the damage nothing is written. On `main` such a filter
  that colours transparent pixels is `Closure::Unbounded`, and `close_over` answers
  `Full(Unbounded)` for a set that holds one before it tests any overlap, so one tinted icon
  makes every partial frame of the window a full one. `read_closure` answers `Closure::None`
  for it, and `direct_closures` pushes nothing.
- **A filter with a kernel, a program or a transform stage keeps the closure `main` gives it**: the
  footprint of its content under the filter, grown by the reach of its kernels and programs, read and
  written whole (`filter_closure`). A stage of it that colours transparent pixels adds nothing:
  outside that footprint its input is transparent and its output is one colour, which the damage alone
  redraws. A blur's texels are the same in a partial frame and a full one (ADR-0506 §3), which is
  what shrinking such a closure to the damage grown by the kernel's reach needs; this record does
  not claim it.
- **A filter that holds a tiled blur has the closure of its clips.** Its output at a pixel
  reads its input anywhere, so damage that meets it takes all it writes. `direct_closures`
  gives it `Bounded { reads, writes }` of its scope's reach on the surface, which the chain's
  clips cut (`Geometry::entry_reach`, the read it makes for a chunk that reads the
  destination), and `Closure::Unbounded` only where no clip bounds it, which is what `main`
  answers for every such blur. The cost is one walk of the filter's chain in each frame's
  closure, O(depth), counted with the reads `direct_closures` already counts.
- **`LayerDiffer`, the oracle a footprint must cover (ADR-0304 §11), states the same bounds.**
  Three of its arms set `clipped = false` on `main` and place the whole surface (`place`):
  the arm for an opacity layer whose composite reaches past its content, and the two for a
  filter that colours transparent pixels. Each keeps `clipped`, so each places the region its
  clips allow, which is what the scene's links give and what the engine composites. The two
  filter arms push no `Closure::Unbounded`. A tiled blur has no arm of its own: what is drawn
  under an image filter already reaches all its clips allow, and a tiled blur that takes an input
  pushes the bounded closure of that region. With them `patch_damage_covers_diff_damage` holds over
  scenes with a tint and a tiled blur under a clip and, with the blend group, a `DstIn` group.

### §7 A group's region and cost, and who may avoid it

**A group's region.** A group is one offscreen target and one composite, and the target is cut to
what the group holds. The engine answers it from the items it recorded for the group, where the
layer closes (`offscreen_layer`, `crates/flui-engine/src/painter/bounds.rs`):

- The region is the device box of the recorded items, each cut by its scissor and rounded out to
  whole pixels, inside the clip in force. A 40 × 40 icon is drawn into a 40 × 40 target however
  large the clip around it is.
- An image filter's input is cut the same way, and its output is that box passed through the filter's
  stages and cut by what can show of it (`FramePainter::filter_desired_output`,
  `painter/image_filter.rs`).
- A group whose composite reaches past its content and a tint that colours transparent pixels keep the
  clip in force: each writes every pixel its clips allow. So does an item with no finite box.

The box is the recorded one, so it holds what the map, the clip and the pixel snapping of the frame made
of the content. A fold over the scene's stored bounds was weighed and is not made: it answers the same
question from bounds that are wider (a glyph run's ink, a moved row's spare pixel, a kernel's linear
reach), on every frame of every group, for a target that is never smaller.

**Measured.** `FLUI_REQUIRE_GPU=1 cargo heli bench -p flui-engine --features testing --bench
offscreen_resource_cache -- "effect_group|mask_depth"`, on this container's software Vulkan
(Mesa 25.2.8 lavapipe, four cores), from recording to the last readback byte, criterion median
of 20 samples. The rows are `effect_groups` in
`crates/flui-engine/benches/offscreen_resource_cache/`: a red square with a blue rectangle over
its left half, under no layer, under one and under one nested in another. The two cover the surface, so
each group's region is the whole of it.

| Group, milliseconds | 128 × 128: none | one | two nested | 512 × 512: none | one | two nested |
|---|---|---|---|---|---|---|
| Alpha 0.5, source-over | 0.43 | 0.82 | 1.26 | 1.46 | 3.57 | 4.36 |
| Alpha 0.5, `Multiply` | 0.44 | 0.81 | 1.27 | 1.86 | 3.20 | 4.09 |
| Alpha 1, `DstIn` | 0.36 | 0.81 | 1.25 | 1.69 | 2.98 | 4.95 |
| Colour filter, grayscale | 0.35 | 1.11 | 1.85 | 1.79 | 3.97 | 7.00 |
| Blur, sigma 3 | 0.39 | 1.72 | 2.99 | 1.58 | 10.46 | 18.55 |

The five rows under "none" are one scene, and their spread (0.35 to 0.44 ms, 1.46 to 1.86 ms)
is the noise of one run: a difference below about 0.4 ms at 512 × 512 ranks nothing. Above it
the rows say this:

- an opacity group costs 0.8 to 2.1 ms at 512 × 512 and about 0.4 ms at 128 × 128, with any
  mode: the mode is a blend state of the composite, and neither the first group nor the second
  is the dearer one beyond the noise;
- a colour filter's group costs 2.2 to 3.0 ms and 0.75 ms, about twice an opacity group;
- a blur of sigma 3 costs 8 to 9 ms and 1.3 ms for each group, three times an opacity group
  on the small target and four to ten times on the large one;
- every cost grows with the target's pixels (sixteen times the pixels cost six to seven times
  the blur and two to five times the others), so the region rule above is the lever: a group
  over a 40 × 40 icon is not a group over the viewport.

The committed `mask_depth` rows of the same bench, where each level is a `ShaderMaskLayer`
(one isolated group and a shader drawn over its whole target with `DstIn`), give 1.51, 3.17,
9.92 and 19.04 ms at depth 0, 1, 4 and 8 at 512 × 512 in the same run: 2.2 ms for each level,
at the top of an opacity group's range.

A software rasteriser pays for every pixel on the CPU, so these are the shape of the cost and
not a hardware figure. The cost on a hardware GPU is not measured. The change that builds the
blend group commits a perf scenario of one group and one mask (`blend_group_frame`, `crates/flui-engine/tests/perf.rs`)
and holds its render passes, texture copies and texture creations with `Baselines`; the size of their targets
is held by the test of the region (Confirmation, §7), and the run on a desktop GPU and a tiling mobile GPU is a
row of `platform-parity.toml`.

Three rules follow:

- **The engine avoids a group only where the pixels are equal.** It already draws a
  source-over opacity group without a target when its draws are disjoint
  (`try_elide_opacity_segment`, `crates/flui-engine/src/painter/opacity_elision.rs`), the
  check Flutter's display list and Impeller make (`dl_builder.cc:726-728`,
  `impeller/display_list/canvas.cc:1848-1854`), and never for an isolated group (§3). No
  author-facing switch trades pixels for speed. Compose's `CompositingStrategy.ModulateAlpha`
  is such a switch, and it "can provide different results" when content overlaps
  (`compose/ui/ui-graphics/src/commonMain/kotlin/androidx/compose/ui/graphics/layer/CompositingStrategy.kt:56-66`).
- **A node's composite, clip and colour filter may become one group.** Today each of a node's
  effect layers opens its own saved layer. §2's order is the order of one saved layer for those
  three, so the engine may open one for them when the mode keeps the destination under a
  transparent source, and a chain of colour filters in one saved layer can then run as one
  pass. That fold is an engine change with its own measurement. This record requires only that
  it stay exact. An image filter stays a group of its own (§2).
- **No group's pixels are kept between frames.** A kept texture is option 9.

### §8 Failure paths

- **A filter parameter that is NaN or infinite cannot be built.** Every number a filter holds
  is a type whose constructor refuses NaN and both infinities with a typed error, as
  `BlurSigma` holds a shadow's blur on `main` (ADR-0309 §4) and `ImageTransform` holds a
  transform filter's coefficients (`try_new`, `InvalidImageTransform::NonFinite`).
  `flui-painting` owns `ColorFilter` (`paint/image.rs`) and `ImageFilter` (`paint/effects.rs`),
  and the parameter types are a module of it beside them:

  ```rust
  // crates/flui-painting/src/paint/effect_parameter.rs
  /// An effect parameter was NaN or infinite.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
  #[error("an effect parameter is NaN or infinite")]
  pub struct NonFiniteParameter;

  /// A filter's sigma or radius, in the space that states the filter (§5): finite and not
  /// negative. Zero filters nothing.
  #[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
  pub struct FilterLength(f64);

  impl FilterLength {
      pub const ZERO: Self;

      /// `length`, with a negative one and `-0.0` as zero. For literals; use
      /// [`Self::try_new`] for computed values.
      ///
      /// # Panics
      ///
      /// If `length` is NaN or infinite. In a const context the panic is a compile error.
      pub const fn new(length: f64) -> Self {
          match Self::try_new(length) {
              Ok(length) => length,
              Err(_) => panic!(
                  "FilterLength::new takes a finite literal: build a computed length with \
                   FilterLength::try_new"
              ),
          }
      }

      /// `length`, with a negative one and `-0.0` as zero.
      ///
      /// # Errors
      ///
      /// [`NonFiniteParameter`] for a length that is NaN or infinite.
      pub const fn try_new(length: f64) -> Result<Self, NonFiniteParameter>;
      pub const fn get(self) -> f64;
  }

  /// A colour adjustment's amount on an open range: finite.
  #[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
  pub struct FilterAmount(f32);

  /// A colour adjustment's amount on `0.0..=1.0`: finite, and a value past an end is that end.
  #[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd)]
  pub struct UnitAmount(f32);

  // Both: `const fn new(amount: f32) -> Self` with `FilterLength::new`'s rule and a message
  // that names its own `try_new`, `const fn try_new(amount: f32) -> Result<Self,
  // NonFiniteParameter>` and `get(self) -> f32`; `UnitAmount::ZERO` and `UnitAmount::ONE`.
  ```

  ```rust
  // crates/flui-painting/src/paint/effects.rs
  pub struct ColorMatrix { /* values: [f32; 20], private and finite */ }

  impl ColorMatrix {
      /// For literals; use [`Self::try_new`] for computed values.
      ///
      /// # Panics
      ///
      /// If a cell is NaN or infinite, with a message that names `ColorMatrix::try_new`. In a
      /// const context the panic is a compile error.
      pub const fn new(values: [f32; 20]) -> Self;
      /// # Errors
      ///
      /// [`NonFiniteParameter`] for a cell that is NaN or infinite.
      pub const fn try_new(values: [f32; 20]) -> Result<Self, NonFiniteParameter>;
      pub const fn values(&self) -> &[f32; 20];
      pub fn brightness(amount: FilterAmount) -> Self; // and contrast, saturation, hue_rotate
      pub fn opacity(opacity: UnitAmount) -> Self;
      pub fn lerp_from_identity(other: &ColorMatrix, t: UnitAmount) -> Self;
      /// # Errors
      ///
      /// [`NonFiniteParameter`] for a product whose cell overflows.
      pub fn try_multiply(&self, other: &ColorMatrix) -> Result<Self, NonFiniteParameter>;
  }

  pub enum ColorAdjustment {
      Brightness(FilterAmount),
      Contrast(FilterAmount),
      Saturation(FilterAmount),
      HueRotate(FilterAmount),
      Grayscale(UnitAmount),
      Sepia(UnitAmount),
      Invert(UnitAmount),
      Opacity(UnitAmount),
      Matrix(ColorMatrix),
  }

  pub enum ImageFilter {
      Blur { sigma_x: FilterLength, sigma_y: FilterLength, tile_mode: TileMode },
      Dilate { radius: FilterLength },
      Erode { radius: FilterLength },
      // `Matrix`, `ColorAdjust`, `ColorLut`, `Compose` and `Transform` as on `main`
  }
  // `ImageFilter::blur`, `blur_directional`, `blur_with_tile_mode`, `dilate` and `erode`
  // take `FilterLength` where they take `f64` on `main`, and `ColorFilter::matrix` takes a
  // `ColorMatrix` where it takes `[f32; 20]`.
  ```

  Each value of the record is covered:

  | Parameter | Its type |
  |---|---|
  | A blur's two sigmas, a morphology's radius | `FilterLength` |
  | A colour matrix's cells, in `ColorFilter::Matrix`, `ImageFilter::Matrix` and `ColorAdjustment::Matrix` | `ColorMatrix`, whose field is private |
  | Brightness, contrast, saturation and a hue rotation | `FilterAmount` |
  | Grayscale, sepia, inversion and an adjustment's opacity | `UnitAmount`. CSS clamps these four at 1 and refuses a negative amount (Filter Effects Level 1, "Supported Filter Functions"): an amount past an end is that end |
  | A transform filter's coefficients | `ImageTransform`, already validated on `main`; a move that leaves a coefficient that is not finite is `try_translated`'s error, as on `main` |
  | A mode filter's colour | `Color`, whose private storage excludes NaN and infinity on `main` |
  | A lookup table | `ColorLut`, bytes checked by its `try_from_*` constructors on `main` |

  `ImageFilter::OverflowIndicator`, a debug-only variant that drew nothing and that nothing built, is
  deleted.

  A negative sigma or radius is zero, and a `UnitAmount` past an end is that end: an animation
  that overshoots an end filters as at the end. No other value is changed by its constructor.
  The constructors that compute a matrix from finite amounts give finite cells: brightness,
  contrast and saturation are sums of an amount and a product of an amount by a constant
  below 1, which round at `f32::MAX` and do not overflow, `lerp_from_identity` moves no cell
  further than its distance from the identity, and `hue_rotate` reduces its degrees modulo 360
  before it takes radians. A product of two matrices can overflow, so `multiply` becomes
  `try_multiply`.
- **A literal is built by `new`, a computed value by `try_new`.** Each parameter type has a
  `const fn new` beside `try_new`, documented "for literals; use `try_new` for computed
  values". It maps a finite value as `try_new` does and panics on NaN or an infinity. This is
  the convenience twin [`docs/PANIC-POLICY.md`](../PANIC-POLICY.md) allows over a fallible
  form whose failure is a programming error: a `# Panics` section, a `try_` form with a typed
  error, and a message that names it, which is also how `AGENTS.md`'s "Rules a reader holds"
  takes a production `panic!` ("names its invariant (`BUG: `) or its `try_` twin"). The message
  carries no `BUG:` prefix: a literal that is not finite is the author's error, and
  `flui_foundation::panic::is_internal_invariant` would report it as a defect of FLUI. A
  panic in a `const fn` takes a literal message, which is the shape above. Where `new` is
  evaluated in a const context (a `const` or `static` item, a `const { … }` block) the panic
  is a compile error (E0080); where it is called at run time it panics when it runs. An
  authored filter:

  ```rust
  // A literal in a `const` item: `FilterLength::new(f64::NAN)` here does not compile.
  const FROSTED: FilterLength = FilterLength::new(12.0);

  ImageFiltered::new(ImageFilter::blur(FROSTED)).child(card);
  ImageFiltered::new(ImageFilter::ColorAdjust(ColorAdjustment::Grayscale(UnitAmount::new(0.6))))
      .child(photo);
  ```
- **Where a number enters, its caller chooses.** A widget (`ImageFiltered`, `ColorFiltered`,
  `BackdropFilter`), a builder (`ImageFilter::blur`, `ColorFilter::matrix`), a render
  object's setter, a `PaintFilter` and the scene take these types and never an `f64` or
  `f32`, so a computed number (a sample, a sum, a value read from a setting) goes through
  `try_new` at the author's site and `NonFiniteParameter` is handled there. A deserialised
  filter or matrix runs the same `try_new`, as `ImageTransform` and `CubicResampler` do on
  `main` (`flui-painting`'s `ARCHITECTURE.md`, §20), so a value that is not finite fails the
  read and builds no filter.
- **An animation step that is NaN or infinite is not applied to a filter.** A producer that
  builds a filter from an animation's sample (a tween between two filters, a closure of the
  producer) builds it through `try_new`, so each step is a `Result`. It applies an `Ok` step.
  On an `Err` it keeps the filter it holds, requests no update, and then reports the refused
  step at `tracing::debug!`, since a subscriber is user code; the next finite step applies.
  The step a producer runs, for a blur:

  ```rust
  // The sample of the author's curve is a computed value.
  match FilterLength::try_new(sample) {
      // COMPOSITED_LAYER_UPDATE: the child is not painted (§1).
      Ok(sigma) => node.update(&mut RenderImageFiltered::new(ImageFilter::blur(sigma))),
      // The filter of the step before stays.
      Err(NonFiniteParameter) => RenderUpdateImpact::NONE,
  }
  ```

  This is the rule the animation layer holds on `main`: `AnimationController` drops a tick
  whose value is not finite and keeps its value (`tick_time_based`), ends a simulation run
  whose sample is not finite (`tick_simulation`), and warns once (`non_finite_warned`), and
  `AnimatedValue` refuses a vector with a component that is not finite
  (`AnimationError::NonFiniteComponent`). A step that is not finite therefore comes from a
  curve, a tween or a closure of the author's. An author who computes a sigma in `build`
  chooses at that site, the last filter or `FilterLength::ZERO`.
- **A group's alpha keeps its mapping.** `PaintOpacity::new` and `GroupComposite::new` take an
  `f64` and map it as `PaintOpacity::new` documents on `main`: NaN and a negative alpha are 0,
  positive infinity and an alpha above 1 are 1, and both zero signs are positive zero. An
  alpha is not a filter parameter. After the clamp every value of its domain has one meaning,
  how much of the group shows, and NaN has a reading on `main`, nothing shown, which this
  record does not revisit; `unit_alpha`, which reads it as everything shown, is deleted (§3),
  so the reading is one. A filter parameter that is NaN has no meaningful image: no sigma, cell
  or amount is the one the author meant (option 20). Moving every opacity widget and render
  object (`Opacity`, `SliverOpacity`, `AnimatedOpacity`, `Image` and their producers) from an
  `f64` to a validated alpha is outside this record. An animated opacity is unchanged:
  `OpacitySample::sample` maps each sample through `PaintOpacity::new`, so a sample that is
  NaN or negative infinity is alpha 0 and hides the subtree for that step (a `PAINT` and a
  `SEMANTICS` update when the alpha before was not 0), positive infinity is alpha 1, and the
  next sample applies. The keep-last rule above is for filter parameters alone.
- **`BlurSigma` keeps its `Option`.** ADR-0309 §4's `BlurSigma::try_new` answers `None` for a
  sigma that is NaN, infinite, negative or above `BlurSigma::MAX`, and this record does not
  move it to `NonFiniteParameter`. Its refusal is a range as well as finiteness, so that error
  would misname a negative sigma or one of 129. Its one production caller is
  `from_blur_radius`, which maps a finite radius into the range and whose `None` its callers
  read as no shadow (`styling/box_shadow_paint.rs`, `text_painter/decor.rs`), an outcome
  a typed error would not change; its other callers are tests. A `FilterLength` is not a
  `BlurSigma`: a filter's length has no bound of its own, and one past the greatest a pass draws
  is drawn as that greatest.
- **`skip_paint` keeps the meanings that remain.** A node is skipped for a composite that
  `is_hidden()` (§3) and for the reasons it has on `main`. No filter value hides a node, and a
  backdrop filter always filters what is behind it.
- **The engine checks what a type cannot.** No `ImageFilter` holds a length that is NaN,
  infinite or negative, or a matrix cell that is not finite, so the engine has no arm that refuses
  one: `filter_chain::stated_length`, the colour-matrix arm of `ImageFilterSpec::validate` and the
  matrix test of `ImageSourceFilter::from_filter` have nothing left to ask. A length
  past the greatest a pass draws once §5 has scaled it (`BlurAxis::MAX_SIGMA`,
  `MAX_MORPHOLOGY_RADIUS`) is drawn as that greatest, and one too small for an `f32` as zero, so
  neither leaves a layer out of its frame: an animation that ends near zero passes through such
  lengths. What it still refuses is a map: a chain whose transform steps take the map of the lengths
  after them past the finite range (ADR-0468 §1).
- **A filter whose passes go past the engine's sampling budget** is the engine's to refuse
  (`GpuResources::admit_effect_work`), as for a backdrop filter.
- **A morphology the device axes cannot hold** is drawn by the box around its kernel, and
  reported once for its layer (§5). No frame is refused for it.
- **A transform filter that cannot follow its node** (the move leaves a coefficient that is not
  finite) keeps the filter as stated, with a warning, as the backdrop filter's lowering does
  (`filter_moved`, which serves both).
- **No user code runs.** `paint_effects` stays pure, so a filter effect adds no point where a
  callback, a `Drop` or a waker runs under the walk. A panic in an object's `paint_effects` is
  contained in its node as a paint panic is (ADR-0478): its box is filled, and the panic of a
  layer update repaints the boundary without it.
- **Nesting.** A group counts toward the engine's limit of 64 nested effects, past which the
  engine opens no layer and records a typed limit error (`RecordError::Limit`,
  `save_layer_impl`).
- **A program's uniforms** are the one part of a filter no type holds finite: the engine refuses
  a program one of whose uniforms is NaN or infinite, as on `main` (`filter_chain::lower`).
- **A patch that cannot apply.** A change of layer kind at one position, or an effect that takes
  another class or step of reach (§6), is refused by the walk and repaints the boundary.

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

This record supersedes these clauses:

| Record | Clause | What it becomes |
|---|---|---|
| ADR-0304 §4 | "the renderer takes a blur or morphology kernel in physical pixels whatever the transform, so a bound in the boundary's space, which a shrinking ancestor shrinks, cannot hold it" | The renderer scales a kernel by the map from the filter's space to the surface, on each axis (§5). A stored bound holds a filter's reach in the filter's own space, by the linear bound of §6, and the kernel holds the device pixels its stages add, beside those ADR-0425 added. A blur whose tile mode is not `Decal` has no such reach, so what it takes is unbounded |
| ADR-0304 §4 | "A filter adds its own kernel to the maximum of its children's" and "inside a boundary a filter moves what it takes and leaves its spread to the kernel" | A filter with a local reach, a uniform magnifier among its stages, grows its scope's bound by its lengths and adds its pixels to the kernel (§6). Any other transform stage keeps the rule the section gives it |
| ADR-0304 §6 | A filter that colours transparent pixels has `Closure::Unbounded` (`read_closure`) | A filter whose stages each read one pixel has `Closure::None`, whatever it writes. One with a kernel keeps the closure of its content's footprint. One that holds a tiled blur has the bounded closure of its scope's reach, and `Unbounded` only where no clip bounds it (§6) |
| ADR-0304 §6 | "for a blur, the kernel's reach as the renderer implements it, under the norm of the CTM" | Under the device kernel of §5, on each axis |
| ADR-0490 §1 | "a transform scope or the node's own transform effect makes a bounded reach `Unbounded`" | A node's own effects close over its reach by the widest of their classes: `Near` grows a bounded reach by its margin, `Moved` makes it `Unbounded`, and `Everywhere` makes the reach `Unbounded` whatever the node inked (§6) |
| ADR-0490 §2 | "Inside a transform scope, under a node's own transform effect and inside a pinned scope a cull that is not `Shut` is `Open` again: no transform shows what no clip leaves room for" | Also under a node whose own effects hold one whose `effect_reach` is not `Ink`, and `Shut` stays shut under every class (§6) |
| ADR-0490 §2 | "An update of a node's own effects can bring or take a transform and so open or close the cull below it" | So can one that takes an effect to another class. It is refused like a change of layer kind, and the paint in its place records the chunks below the node again (§6) |
| ADR-0490 §3 | "The parts decide, and not the reach of the whole" | A node under a `Near` effect of its own is one part: the filter draws one group over one box (§6) |
| ADR-0490 §3 | "A scale the scene applies above the content is the one case the walk cannot see" | The walk reads no map (ADR-0539). A shear widens the box drawn for a node under a morphology of its own past the stated kernel, which the walk answers by (§6) |
| ADR-0490 §7 | "Three things keep the two equal" | A fourth: an update is settled as a patch or a paint before any boundary is served, so a paint reaches every boundary it places (§6) |
| ADR-0321 §1 | `opacity`: "its own, every ancestor's and their paint scopes', multiplied" | Each factor is the composite's `shown_alpha` (§3): a subtree drawn under a mode that shows no colour of its source is presented at 0 |
| ADR-0468 §1, as decided on 2026-12-16 | "Any other kernel is refused with `TURNED_KERNEL`, never drawn along snapped axes, until ADR-0447 §5's bounding kernel is built" | A blur is drawn as stated and a morphology by the box around it (§5). §1 states this rule now |
| ADR-0468 §1, as decided on 2026-12-16 | "Every leaf's sigma or radius is held to `filter_chain::stated_length`", and "A device length the lengths map takes past an `f32` or rounds to zero is `GeometryError::Unrepresentable`" | A stated length is a `FilterLength`, which no leaf holds wrong, and a device length past the greatest a pass draws is that greatest, one too small for an `f32` zero (§8). §1 states this rule now |

ADR-0102 §6 stands: a group composites its whole region with its mode. ADR-0099 §1 to §4 state
the same rule and are superseded by ADR-0102, so this record cites ADR-0102 alone.

The changes that build each section rewrite these, by path:

- `crates/flui-layer/ARCHITECTURE.md`, the damage paragraph: the sentence that gives a
  backdrop filter "the larger of its local reach scaled by the transform and the renderer's
  physical-pixel growth"; the sentence that a colour or image filter that paints transparent
  black "has no bound and makes the frame `Full(Unbounded)`"; "an opacity layer whose blend
  changes pixels under a transparent source damages the whole surface", which becomes the
  region its clips allow; and the two reasons it gives from the engine, "the engine composites
  the offscreen unscissored" and "since the engine composites its whole output", which the
  engine does not do (§6). Beside it, the sentence that a subtree carries "the device-pixel
  kernel its filters spread by (the renderer takes a kernel in physical pixels…)".
- `crates/flui-layer/src/scene/geometry/scope.rs`: the documentation of `Scope` and of
  `Scope::through` ("A filter moves what it takes and adds its spread to the kernel
  (`device_spread`)…").
- `crates/flui-layer/src/damage/closure.rs`: the documentation of `read_closure`,
  `footprint` and `device_spread`, each of
  which states the renderer's kernel as physical pixels or covers two readings of a sigma, and
  `read_closure`'s sentence that "the renderer composites its whole output unscissored".
- `crates/flui-layer/src/damage/differ.rs`: the comment of the colour-filter arm of
  `LayerDiffer` ("The renderer records its child under the damage scissor but composites the
  filtered result without one…"). The engine cuts that composite by the scissor
  (`save_layer_impl`), so the comment states a renderer `main` does not have, and it goes with
  the arm's `clipped = false` (§6).
- `crates/flui-engine/src/tests/damage_readback/layer_effects.rs`:
  `a_change_in_a_shrunk_blurs_halo_matches_a_full_frame`. Its comment says the renderer blurs
  "with the filter's sigma in physical pixels whatever the transform", and it expects a halo of
  the renderer's kernel of that sigma under a transform that shrinks to a quarter. The expectation
  changes because the rule does: the halo shrinks with the content.
- `crates/flui-engine/ARCHITECTURE.md`: its sentence that on both paths a kernel the device
  axes do not hold under the lengths map is refused, which becomes §5's rule for both filters:
  every affine transform, with the box around a morphology where the axes do not hold
  it. Beside it, "a non-finite matrix omits
  the draw" for a decoded image's filter, which no `ColorMatrix` reaches once its cells are
  finite by construction (§8).
- `crates/flui-painting/ARCHITECTURE.md`: the "Paint values" row, whose filters take the
  parameter types of §8, and §20, "Serialized paint values pass the constructor's admission
  rules", which gains `FilterLength`, `FilterAmount`, `UnitAmount` and `ColorMatrix` beside
  `ImageTransform` and `CubicResampler`.
- Every sentence that gives three effects as the whole order, in each spelling: "opacity,
  clip, transform" (`crates/flui-rendering/ARCHITECTURE.md`,
  `pipeline/owner/paint/effect_layers.rs`, `storage/node.rs`, the comment of the patch arm in
  `pipeline/owner/paint.rs`), "opacity, clip, and transform"
  (`traits/render_box.rs`, `traits/render_object.rs`, `traits/render_sliver.rs`) and "no
  opacity, clip, or transform layer" (`traits/paint_effects.rs`).
- `crates/flui-rendering/ARCHITECTURE.md`: the `ImageFiltered` and "`blend` on `PaintOpacity`"
  rows of "Deferred producers", and "A paint leaves out what a fragment clip hides", which
  names a transform scope and the node's own transform as what opens the cull.
- `crates/flui-rendering/src/pipeline/owner/paint/reach.rs`: the module documentation and
  `ScopeReach::Through` ("an opacity, a clip this module does not bound").
- `docs/gaps.md`: the entry "No widget filters its subtree's colours or pixels" closes with
  the filter field. Two entries open: the box a turned or sheared morphology is drawn by
  (§5), and the fold of a node's composite, clip and colour filter into one saved
  layer (§7). The entry on the engine's limits
  gains the node with a morphology under a shear (§6), and "A hidden row
  that holds a repaint boundary or a transform is painted to learn its reach" gains the row with a
  filter of its own around the boundary (§6).

The spec that builds this record changes with it, in
`docs/plans/specs/render-object-coverage/`:

- `requirements.md`, the subtree filter's acceptance: the test of a clip and a filter on one
  node is two tests, a structure test in `flui-rendering` and a readback in `flui-engine`
  ("Confirmation"). The blend group's requirement "A group that is fully transparent or empty
  pushes no layer" becomes §3's rule: the layer stays, and the engine composites nothing for a
  group that is empty under a mode that keeps the destination.
- `tasks.md`: the tasks of the subtree filter and of the blend group name the files this record gives
  them in each crate, the tests of "Confirmation", and the traps a read of the design found.

### What each change builds

Four changes build this record, the filter first.

- **The parameters and the kernel** build §8's parameter types with the filter constructors that take
  them, the deletion of the engine's arms for a parameter that is not finite, the closing of
  `ColorFilter`, and §5's `device_sigma` and `device_radius` with two of their three callers: the
  lowering of a backdrop and of a `Compose` chain, and the scene's closures. A layer filter's
  lengths stay device pixels, since the bound a scene stores for one holds no larger kernel before
  §6.
- **The reach** builds the rest of §5, a layer filter's lengths as its node's and the report of a
  kernel that is not exact, with the readback that draws the two filters under a scale, a turn and a
  shear, and the scene's half of §6: `local_reach` with the stored bound, the
  closures and the differ's filter arms.
- **The filter field** builds §1, §2, the walk's half of §6 and §8's rule for an animation step:
  `EffectReach` and `ReachStep` in the walk and in the patch arm, the settling of every update before a
  boundary is served, the field and its lowering, the two producers and their widgets, `is_identity`
  and the engine's guard. No node states a filter before it, so nothing asks the walk for the class of
  one.
- **The blend group** builds §3, §4 and the rest of §8: `GroupComposite` and every reader of
  the table, the deletion of `force_isolation`, the differ's opacity arm and the arm of
  `ScopeReach::of` for an opacity scope (§6), `RenderBlendGroup`, `RenderMask` and their widgets, the
  tests that hold §7's region, and the perf scenario.

### Consequences

- Good, because a colour filter, an alpha and a blend mode that keeps the destination animate without
  a `paint` of the subtree, and a blur with a paint at each step of its reach it crosses, where Flutter
  repaints for a colour filter and adds a boundary for the others.
- Good, because a node's alpha and blend mode are one group by construction, and its clip and
  colour filter can join that group without a change of pixels.
- Good, because a node's clip bounds its blur and its tint in the footprint. A tint owes no
  damage closure and a tiled blur's closure is its clips, so neither makes every partial
  frame a full one, as each does on `main`.
- Good, because a row under a blur of its own is left out by a clip like any other row, once
  its halo cannot reach the clip.
- Good, because a blur keeps its logical radius at every pixel ratio and under every scale, on
  each axis, and a subtree blur and a backdrop blur read one function.
- Good, because the identity of a composite, the isolation, a filter's device length and an
  effect's reach each have one function, where `main` has a copy of the first in each reader
  and two units for the third.
- Good, because a group over a small subtree is drawn into a target of that subtree's
  footprint.
- Good, because a parameter that is NaN or infinite reaches no filter, layer or engine pass:
  the paint walk has no rule for a filter that hides its node, a backdrop filter always
  filters its backdrop, the engine's arms for such a parameter are deleted, and an animated
  filter holds its last value at a bad step, as the animation controller does.
- Good, because an authored literal costs one `new` and is checked when the program is
  compiled, where it sits in a const context.
- Bad, because a foreground blur under a scale draws a kernel of another size than it does
  today: its sigma becomes logical. A backdrop blur does not change, since its sigma already
  is. The change is a changelog entry of the change that builds §5.
- Bad, because a morphology under a turn or a shear is drawn by the box around its kernel, wider
  towards the corners. Skia draws it in a space the filter is aligned with and resamples (§5). Every
  filter is drawn, where `main`'s backdrop leaves out of
  the frame a layer whose kernel a turn moves off the device axes.
- Bad, because a node with an alpha and an image filter is two groups, and a fade over a blur
  rasters the blur again on every frame of the fade (§7's blur row). Option 9 would avoid it.
- Bad, because a stored bound over-reports a small blur by the linear bound of §6, and the
  paint walk's margin, one length for every side on a step, by twice to four times that for an even
  blur.
- Bad, because a blur that animates paints the boundary that holds it at each step of its reach it
  crosses, five times from sigma 0 to 40, and in a clip the content that placed the boundary there
  once after each, where a patch changes one layer (§6).
- Bad, because a filtered row that holds a repaint boundary is not measured, so it is painted into the
  content however far it is from the clip, as a transformed one is. `docs/gaps.md` has the entry (§6).
- Bad, because the paint walk leaves out a blurred row whose drawn kernel reaches its clip,
  under a map that shears or turns an uneven scale (§6). The miss is recorded in `docs/gaps.md` with
  the kernel the engine draws there.
- Bad, because a blur whose tile mode is not `Decal` is never left out by the cull, and
  damage that meets it takes all its clips allow.
- Bad, because an author writes `FilterLength::new(4.0)` where `main` takes `4.0`, and a
  computed value through `try_new` with its error handled at that site (§8).
- Bad, because a `new` called at run time with a value that is not finite panics there:
  outside a const context the compiler does not see the literal, and a computed value passed
  to `new` instead of `try_new` is a panic no type refuses.
- Bad, because an alpha and a filter parameter answer NaN in two ways: an alpha maps it to 0
  and a filter parameter refuses it (§8). An animated opacity hides its subtree for a step
  that is not finite, where an animated filter keeps its value.
- Bad, because a transform stage of a filter moves pixels and nothing else: hit testing,
  semantics bounds and the presented rect stay the layout's, as under Flutter's
  `ImageFiltered` and a CSS `filter`. A node that is to be hit where it is drawn states the
  `transform` field.
- Bad, because a fade that ends at alpha 1 changes what a blend inside it reads, unless the
  fading node isolates its group (§3). CSS and Flutter have the same step.
- Bad, because `PaintOpacity` and `OpacityLayer` are named for the alpha and now carry a mode
  and an isolation. A rename moves every opacity producer and is not made here.
- Bad, because a blur that should spill past a clip, or an opacity inside a filter, needs a
  second node, and a mask clips to its box.
- Bad, because a mask costs two groups, and a destructive mode on a node reaches every pixel
  the clips above it allow and is never left out by the cull.
- Neutral, because the contrast audit answers `UnresolvedEffect` for text inside a filter or a
  group that changes its content's pixels, and `PaintedOver` for text a group drawn later reaches,
  which one that reaches past its content does wherever its clips allow (§3). Text in
  a group that is isolated and nothing else stays resolved. On `main` the arm marks the
  children of a group only, so text in a mask's content would read as resolved.
- Neutral, because a node with effects is still no repaint boundary: its layers live in the
  enclosing boundary's content (ADR-0253).

### Confirmation

Each test names the crate that owns the line it pins and fails when the decision is broken.
Pixel decisions are readbacks in `flui-engine`, on lavapipe.

- **The compiler.** `PaintEffects` and `PaintOpacity` are `#[non_exhaustive]`, and
  `PaintFilter` and `GroupComposite` have no public field, so no crate builds an effect outside
  the constructors or states another order. `ColorMatrix`, `FilterLength`, `FilterAmount` and
  `UnitAmount` have none either, so no filter holds a number their `try_new` did not take
  (`new` is `try_new` and a panic). `enter_layer` and `exit_layer` match `Layer` with no
  wildcard, and `ImageFilter` is exhaustive, so a new layer or image filter does not compile
  until each lowering has an arm. `ColorFilter` is exhaustive for the same reason, which it
  states (`#[expect(clippy::exhaustive_enums, reason = "…")]`, ADR-0329): its wildcard arm in the
  engine left the layer of a filter it did not know out of the frame.
- **§1**, in `flui-rendering`'s tests:
  `a_node_with_a_clip_and_a_filter_pushes_the_clip_outside_the_filter` (the layer order, on an
  object that returns both), `a_filter_change_does_not_repaint_the_child`,
  `a_disabled_image_filter_pushes_no_layer`,
  `harness_a_filtered_nodes_effects_read_allocates_nothing` and
  `a_patch_of_four_effects_allocates_as_one_effect_does` under `CountingAllocator`. In `flui-painting`:
  `a_colour_filter_is_an_identity_at_one_value_of_its_kind` and
  `an_image_filter_is_an_identity_at_one_value_of_its_kind` (each row of §1's table, beside values
  that are not one). In
  `flui-engine`, over `GpuWork`: `an_identity_filter_opens_no_group`, a table with a row for
  each identity of §1, each beside a value one step away that opens a group, and a row for the
  identity composite.
- **§2**, as engine readbacks: `a_clip_outside_a_blur_cuts_the_halo` (a pixel two device
  pixels outside the clip is the page, and one inside it at the edge is blurred),
  `a_mode_filter_fills_its_clip_and_no_more`, a row for each filter kind,
  `an_image_filter_under_an_alpha_is_two_groups`,
  `a_filtered_subtree_at_an_offset_paints_at_that_offset` and
  `a_blurred_subtree_at_a_fractional_scroll_offset_repaints_without_an_edge`, which compares a
  partial frame with a full one.
- **§3**, one test for each reader of the composite. Those that read the identity run on a
  group at alpha 1 and source-over that is isolated, which every copy on `main` reads as the
  identity:
  `with_opacity_records_an_isolated_scope` and
  `with_opacity_records_a_dst_in_scope_at_full_alpha` (`flui-rendering`),
  `an_isolated_group_opens_a_target`, whose draws are disjoint and would be elided without the isolation
  (`flui-engine`, by the render passes of the two frames),
  `a_partial_frame_inside_an_isolated_group_matches_a_full_frame`, and `a_child_drawn_in_a_dst_in_scope_is_presented_at_zero`. The audit:
  the rows of `a_layer_changes_what_is_behind_a_text_only_as_it_clips_moves_or_blends` for a text in an
  isolated group, in and under one that multiplies, beside one, and in a mask's content.
  In `flui-layer`:
  `a_composite_is_the_identity_only_at_full_alpha_source_over_and_not_isolated`,
  `an_isolated_composite_at_full_alpha_draws_as_recorded`,
  `an_opacity_layers_inspection_prints_its_isolation` and
  `an_alpha_that_is_not_a_number_hides`. Readbacks:
  `a_blend_group_blends_as_a_whole_with_what_is_behind_it`,
  `a_half_transparent_blend_group_composites_once_against_the_page`, in the passes the group takes at
  alpha 1 (one group is recorded for it: §7's first test), `children_of_a_blend_group_do_not_blend_with_the_backdrop`,
  `a_blend_group_inside_a_faded_parent_blends_with_the_parents_group`,
  `a_dst_in_group_at_alpha_zero_erases_what_is_under_it` and
  `a_blend_mode_change_does_not_repaint_the_child`.
- **§4**: readbacks `a_mask_multiplies_its_content_by_the_masks_alpha`,
  `a_mask_at_a_fractional_offset_leaves_no_edge`, `an_empty_mask_hides_its_content` and
  `a_mask_clips_to_its_box`; in `flui-objects`' harness
  `a_masked_subtree_is_hit_where_its_content_is`, `a_mask_child_is_not_hit_or_published` and
  `mask_shows_its_first_child_inside_its_box`; in `flui-rendering`
  `a_masked_row_outside_a_clip_is_left_out`.
- **§5**, in `flui-painting`: `device_sigma` against a table of maps (an even scale, an
  uneven one, a quarter turn, a turn with one sigma, a turn with two, a shear, an uneven scale
  under a turn): the two lengths of §5's formulas, exact for the first four rows and not for
  the last three, and `device_radius` over the same maps.
  `the_drawn_kernel_bounds_the_stated_one` holds, over random maps and sigmas, that each
  device sigma is the root of the covariance's diagonal and at most the half side of the box
  around the mapped local sigmas. As an engine readback,
  `a_kernel_is_drawn_by_its_lengths_under_the_map_above_it`: for a subtree's filter and for a
  backdrop's, a filter under a map draws the pixels of one under no map, over the same mapped content,
  whose lengths are worked out by hand. Its rows are a blur and an erosion at a pixel ratio of 2 and a
  blur under an uneven scale (three that differ on `main` for a subtree's filter; the backdrop's pass
  there, ADR-0468, and pin that the shared function keeps them), an even blur and a morphology under a
  turn, and a blur of two sigmas and a dilation under a quarter turn.
  `a_blur_off_the_device_axes_is_the_stated_gaussian` compares a blur of two sigmas under six turns and
  an even one under a shear with the Gaussian, for both filters; in `flui-painting`
  `the_passes_of_a_kernel_draw_its_covariance`, `a_kernel_reads_within_its_reach` and
  `a_long_streak_takes_few_fetches` hold how it is split.
  `a_kernel_that_is_not_exact_is_reported_once_for_its_layer` counts the events over frames of a
  dilation under a shear, then under none, then under the shear again, then taken out of the scene and
  put back: one, none, one, none and one, for both filters. In `flui-objects`' harness:
  `harness_image_filtered_keeps_its_pivot_in_the_box`.
- **§6**, in `flui-painting`: `the_linear_bound_covers_the_renderer_reach_at_every_sigma` (the linear
  bound of a sigma against `BlurAxis::reach` over the sigmas the renderer takes),
  `a_filter_no_length_bounds_has_no_reach` (a blur of `Clamp`, `Repeat` and `Mirror` among them, so a
  tiled blur given a length fails it), `a_composition_folds_the_reach_of_its_stages` (a blur and a
  magnifier in both orders, whose
  reaches differ), and
  `the_margin_covers_the_drawn_kernel_under_any_turn` (over random turns, even scales and
  sigmas, the device box of `device_sigma` and of `device_radius`, mapped back, lies inside
  `ReachStep::margin` of its step). In `flui-rendering`'s tests:
  `a_blurred_child_outside_a_clip_is_painted_for_its_halo`,
  `a_blurred_row_far_from_its_clip_is_left_out` (a column of 500 rows, each under a blur of
  its own, in a clip that shows 3: the painted rows are those whose grown reach meets the
  clip, and a second paint walks no clean row), `a_growing_sigma_paints_its_boundary_once_a_step`
  (a sigma from 0 to 40 in 20 steps and in 200, in a boundary under no clip: five paints of the
  boundary, a patch for every other frame; a second
  boundary, which a clip above placed: five more paints of the content that placed it and none of the row
  beside it),
  `a_left_out_row_whose_blur_grows_comes_into_the_content`,
  `a_boundary_whose_blur_grew_is_placed_by_its_new_halo` (a boundary in the scene, kept 240 units past
  the edge of a clip; its sigma grows from 1 to 100 in place, and a scroll then moves it 40 units
  farther, where the reach of the old step, with the cache extent, is out of the clip and the halo of
  the new one is in it: it is drawn),
  `a_boundary_below_a_refused_patch_is_placed_by_the_reach_it_has` (under a node whose own effect
  opens the cull stands a boundary far from the clip, with one inside it: in one pass the inner one's
  ink grows into the clip, the outer one's alpha changes and the node's effect leaves; a second row
  grows the ink a frame earlier: the ink is drawn in both, as a first paint draws it),
  `a_blurred_row_that_holds_a_boundary_stays_in_the_content`,
  `an_effect_opens_no_cull_that_is_shut` with a row for each class above `Ink`,
  `a_row_of_two_runs_under_a_blur_is_one_part` (a run on either side of the clip, whose box the clip
  shows), `a_tiled_blur_is_never_left_out` with a row for each of `Clamp`, `Repeat` and `Mirror` and one
  for a program,
  `a_tint_that_starts_colouring_transparent_pixels_repaints`,
  `an_image_filter_that_gains_or_loses_a_kernel_repaints` (from a blur to a colour matrix and back,
  over a parent of two runs that both show in the clip, with a child that draws nothing between them:
  under the clip the runs are two pictures and under the blur one, so after each update the scene is the
  one a first paint of that tree gives) and
  `a_track_set_on_a_transform_repaints_nothing`; with the blend group,
  `a_child_with_a_destructive_composite_is_never_left_out` and
  `an_empty_erasing_group_stays_in_the_content`. In `flui-layer`'s tests:
  `effect_reach_is_the_coarse_form_of_each_layers_links` (over every layer kind, every stage
  of an image filter and each of the four tile modes, against `effect_links`: the class is
  the widest of the links' classes by §6's table, and a blur of `Clamp`, `Repeat` or `Mirror` is
  `Moved`),
  `a_stored_bound_covers_a_blur_under_any_map_above_it` (a walk of the rects at the edge of what the
  filter draws comes to the boundary by the bound it stores, and past that bound steps over it: for a
  blur, a dilation and a blur and a magnifier composed in both orders, under scales of a
  quarter, one and four, an uneven one, a turn, a shear and a turned uneven scale),
  `a_clip_that_misses_a_programs_input_keeps_what_it_draws_under_a_turn` (a program whose input's
  box a clip in its own content misses and whose drawn box it does not, under a turn in a node above
  that content),
  `a_tiled_blurs_footprint_is_what_its_clips_allow`,
  `a_repaint_inside_a_mask_damages_the_masks_box_alone`,
  `damage_beside_a_clipped_tint_stays_partial`,
  `damage_beside_a_clipped_tiled_blur_stays_partial`,
  `damage_that_meets_a_tiled_blur_takes_its_clips`, and `patch_damage_covers_diff_damage`
  over random scenes that now hold a tint that colours transparent pixels and a tiled blur, each
  under a clip, and with the blend group a `DstIn` group. In `flui-engine`:
  `a_blurs_reach_stays_inside_its_read_closure` over maps that scale,
  `a_partial_frame_beside_a_tint_matches_a_full_frame` (damage beside a clipped filter that writes
  every pixel its clip shows, and damage that cuts through it, the pair option 16 rests on),
  `a_moved_icon_under_a_clamp_blur_leaves_no_smear` (a partial frame against a full one),
  `a_repaint_inside_a_mask_presents_the_pixels_of_a_full_frame`, the rewritten
  `a_change_in_a_shrunk_blurs_halo_matches_a_full_frame`, and
  `a_scale_change_above_a_blurred_boundary_damages_the_new_halo`.
- **§7**: `a_group_takes_the_footprint_of_its_content_and_a_destructive_one_its_clip` and
  `fading_24px_icon_in_4k_window_sizes_offscreen_to_content_while_src_keeps_region` (`flui-engine`, over
  the regions of the recorded groups), `a_clip_outside_a_blur_cuts_the_halo` for a filter's output, which
  holds the halo up to the clip, the `effect_groups` rows of the `offscreen_resource_cache` bench, and
  `blend_group_frame` under `flui_testing::perf::Baselines`.
- **§8**, in `flui-painting`: `a_filter_parameter_that_is_not_finite_is_refused`, a table
  with a row for NaN, `+∞` and `−∞` into `FilterLength::try_new`, `FilterAmount::try_new`,
  `UnitAmount::try_new` and a cell of `ColorMatrix::try_new` and a row for `try_multiply` of two
  matrices whose product overflows, each refused with `NonFiniteParameter`;
  `a_filter_parameter_that_is_not_finite_fails_its_read`, with the `serde` feature: the same
  for a read of each type and of an `ImageFilter::Blur` from a wire value that is not finite;
  `a_negative_length_filters_nothing` (a negative length and `-0.0` are `FilterLength::ZERO`);
  `a_unit_amount_past_an_end_is_that_end`; and
  `every_adjustment_of_a_finite_amount_gives_a_finite_matrix`, over each `ColorAdjustment`
  at `±f32::MAX`, `±f32::MIN_POSITIVE`, zero and a hue rotation past `f32::MAX / π` degrees.
  The trybuild case `a_filter_from_a_raw_float`
  (`crates/flui-painting/tests/compile_fail/`) holds that `ImageFilter::blur(4.0)`, an
  `ImageFilter::Blur` literal with `f64` sigmas and `ColorAdjustment::Grayscale(0.5)` do not
  compile, and `a_color_matrix_literal`, on its own since a type error ends the compiler's run before
  it judges privacy, that a `ColorMatrix` literal does not. The trybuild case
  `a_const_filter_parameter_that_is_not_finite`, beside it, holds that a `const` item of
  `FilterLength::new(f64::NAN)`, `FilterLength::new(f64::INFINITY)`,
  `FilterAmount::new(f32::NAN)`, `UnitAmount::new(f32::NEG_INFINITY)` and a
  `ColorMatrix::new` with one NaN cell each fails const evaluation, its `.stderr` naming the
  `try_new` of the type; the same file's `FilterLength::new(4.0)` in a `const` compiles.
  `a_filter_parameter_built_from_nan_panics_naming_try_new`, a table over the
  four `new` constructors, holds the run-time panic and its message, with no `BUG:` prefix. In
  `flui-objects`: `an_animated_filter_keeps_its_filter_at_a_step_that_is_not_finite`, driving
  a step that is not finite between two finite ones: the node states the filter of the step
  before it, no render object is painted and no layer is updated at that step, and the next
  finite step applies. `an_alpha_that_is_not_a_number_hides` (§3) holds the mapping an alpha
  keeps.
- **§9**: `an_inverted_tinted_image_inverts_after_the_tint`, which also records no offscreen
  group.
- **Hit testing**: `a_filtered_subtree_is_hit_where_it_is_laid_out`, with a row for a filter
  whose transform stage moves the pixels.
- **Replaced forms.** `rg` finds no `force_isolation`, `opacity_is_identity`, `unit_alpha`,
  `ColorMatrix::multiply` or `is_opaque` on a layer in `crates/`, and
  `rg -i 'opacity, clip,? (and |or )?transform'` across `crates/` and `docs/` finds no sentence
  that gives three effects as the whole order.

## Pros and cons of the options

### 1. Fields in the order composite, clip, filter, transform

- Good, because the order is one saved layer's for the composite, the clip and a colour
  filter, so the engine can draw them as one group, and exact, since the clip and the alpha
  apply to the finished filter output in both.
- Good, because the value stays pure in the object and its size, and every effect keeps the
  update-only path.
- Good, because the three existing fields keep their relative order: no existing producer's
  layers move.
- Good, because CSS, Skia's save layer and Compose's graphics layer use this order, so an
  author's expectation of a clipped blur holds.
- Bad, because one order cannot serve every wish, and the others cost a node.
- Bad, because an image filter is a group of its own under any order (§2).

### 2. The filter outside the clip

- Good, because a blur spills past the node's clip, which is what Flutter's
  `ImageFiltered(child: ClipRect(…))` shows.
- Bad, because the node's footprint exceeds its clip by the kernel, and a filter that colours
  transparent pixels reaches every pixel the clips above the node allow, on a node that states
  a clip: its footprint and its group's target are those clips'.
- Bad, because the clip of a saved layer applies to the finished group: this order cannot use
  it, and the node's composite, clip and colour filter cannot be one saved layer's three
  members.

### 3. A blend field beside the opacity

- Good, because each field names one thing.
- Bad, because the two orders are both wrong for one node: the blend inside the opacity blends
  with an empty target, and the opacity inside the blend costs a second group for a result one
  composite gives.
- Bad, because the engine and `OpacityLayer` already hold the two as one composite.

### 4. Paint scopes

- Good, because nesting is free, and the shader mask and the backdrop filter are scopes today.
- Good, because a fragment clip around a scope bounds it for the paint walk, which a clip
  stated as an effect does not.
- Bad, because a scope is opened inside `paint`: a change of filter or mode repaints the
  node's fragment, the cost Flutter's `ColorFiltered` pays.
- Bad, because the order becomes each producer's to state and a patch has no fixed position to
  compare.
- Neutral, because the mask uses scopes (§4): it has no value to animate.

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

- Good, because a change of the composite alone would redraw no content. That is the fade
  over a blur, which this record rasters again on every frame, and nothing moves in it, so the
  kept texture would sit on the pixels it was drawn on.
- Bad, because a kept texture is a copy of the group's content, and every source of that
  content has to reach it: a repaint inside the group, damage that crosses it, a clip above
  it, a scale above it, a pixel-ratio change, a font that loads. The scene keeps no such copy
  today, and each missed source is a stale picture.
- Bad, because under motion or a scale a kept texture is drawn through its own rounding, which
  is the mismatch §6 avoids. ADR-0425 rejected a texture per moving scope for its target's
  cost and because a texture is rastered at one position and scale.
- Bad, because it costs the group's memory for as long as the group lives, where a target from
  the frame's render graph is returned at the frame's end.
- Neutral, because the engine already replays a chunk's kept recording into the group, so the
  redraw is the raster of the group and not its recording.

### 10. Filter lengths in device pixels

The foreground blur on `main`: the sigma is device pixels whatever the transform.

- Good, because the scene's kernel is the renderer's own number, and a stored bound needs no
  linear bound.
- Bad, because a blur authored at 4 is half as wide on a display of ratio 2, and a widget
  cannot correct it: it reads the pixel ratio and no scale above it.
- Bad, because the backdrop blur already scales its sigma on each axis, so `main` has two
  units for one parameter, and a subtree blur beside a backdrop blur of the same sigma would
  differ on every display but one.
- Bad, because CSS, Flutter and Skia state the length in the element's space.

### 11. A kernel the device axes cannot hold is drawn by the kernel whose box bounds it

The device sigmas are the roots of the mapped covariance's diagonal, for every map (§5).

- Good, because no layer is left out of a frame: a squash-and-spin transition and a skewed card draw
  their blur. `main`'s foreground blur draws under every transform (`push_image_filter` reads
  no map), so a refusal would be a regression of this record's making.
- Good, because the drawn kernel reaches every pixel the stated one does, and the stored bound
  covers it by the triangle inequality, with no rule for a turned map and nothing kept beside
  the bound.
- Good, because it is one formula. It is exact wherever the device axes hold the kernel, which
  takes in a blur with one sigma under any turn of an even scale.
- Good, because it is continuous in the map: a transform that starts or ends changes no pixel
  by a step.
- Bad, because the picture is not the stated blur: a directional blur under an eighth of a
  turn is drawn even, and under a turned uneven scale the drawn kernel is wider across the
  squeezed direction than the stated one, by up to the ratio of the two scales.
- Bad, because the paint walk cannot see a map above a content, so the reach it keeps for a
  blurred node does not cover that wider kernel there (§6).
- Neutral, because the least diagonal that blurs no direction less than the stated kernel is
  `(√(Σxx + |Σxy|), √(Σyy + |Σxy|))`. Under a shear `k` its sigma across the shear is
  `σ·√(1 + |k|)`, past the `σ` a bound in local units maps to on that axis, so a stored bound
  would need the map above it. It is refused for that.
- Neutral, because the oblique line of §5 draws a blur as stated, which leaves this option to the
  morphologies.

### 12. A kernel the device axes cannot hold leaves its layer out

`main`'s backdrop blur: a typed error for a turned kernel, which costs the frame that layer and what
draws under it (ADR-0463 §2).

- Good, because no approximate pixel is presented.
- Bad, because a subtree is missing for every frame of a transition that turns it, and for good under a
  skew that stays: one blurred avatar in a skewed card is a hole in the card.
- Bad, because `main`'s foreground blur draws there.

### 13. A kernel the device axes cannot hold draws its subtree unfiltered

- Good, because the frame is presented and costs no group.
- Bad, because a blur that hides its subtree (a spoiler, a locked preview) shows it sharp for
  as long as the transform holds.
- Bad, because the subtree steps from blurred to sharp and back at the frames the transform
  starts and ends.

### 14. A blurred node's reach is its ink grown by a linear bound

- Good, because a column of 500 rows, each under a blur of its own, paints the rows near its
  clip: a row far from it is left out, its reach is kept, and it is not walked while clean.
- Good, because the bound is `LocalReach`, the one the scene's stored bound grows by. The
  walk measures no halo of its own.
- Good, because a sigma animates on the update-only path between the steps of its reach, in both
  directions, and the record of a boundary is written by its paint alone (§6).
- Bad, because the walk reads no map, and under one that shears or turns an uneven scale the kernel §5
  draws is wider than the margin (§6). The miss goes with that kernel.
- Bad, because the margin over-reports: 64 logical pixels for a sigma of 4, where the stored bound
  has 20.
- Bad, because an animated blur paints its boundary at each step it crosses, and the content that
  placed it under a clip after each. A patch that wrote the new reach into the record in place of that
  paint was weighed and is not made: a patch from a blur to a colour matrix would leave chunks cut
  under a cull the next paint does not open, and the record would have two writers. A margin on no
  step would repaint on every frame of a blur that grows.

### 15. A blurred node's reach has no bound

The reach is `Unbounded` for a node that inked, as under a transform of its own.

- Good, because it holds under every map: the node is never left out, whatever is drawn.
- Good, because the walk measures nothing.
- Bad, because `Unbounded` passes up to the nearest fragment clip and no reach is kept for
  it. Every blurred row of a list that is not lazy is painted on every paint of the list, in
  view or not.

### 16. No damage closure for a filter whose stages each read one pixel

- Good, because the engine already cuts each group's composite by the damage and records its
  children whole (`save_layer_impl`), so a partial frame draws the pixels of a full one with
  no growth of the damage.
- Good, because it deletes a rule: `read_closure` answers `Closure::None`, and
  `direct_closures` walks no chain for the filter.
- Good, because one tinted icon no longer makes every partial frame a full one, under a clip
  or under none.
- Bad, because it rests on the engine's cut: a renderer that composited a group past the
  damage would need the closure back. `a_partial_frame_beside_a_tint_matches_a_full_frame`
  holds the pair.

### 17. The closure of a filter that colours transparent pixels is its clips

- Good, because it holds whatever the engine composites.
- Bad, because a partial frame that meets the clip takes the whole clip, and no pixel needs
  it: the engine writes inside the damage alone.
- Bad, because it costs a walk of the filter's chain in each frame's closure, and a tint
  under no clip is still `Closure::Unbounded`.
- Neutral, because a tiled blur keeps this closure (§6): its output at a pixel reads its
  input anywhere.

### 18. A parameter that is not finite cannot be built

Each parameter is a type whose `try_new` refuses NaN and both infinities, with a `const fn new`
for a literal (§8), as `BlurSigma`, `ImageTransform`, `CubicResampler` and `Color` already
refuse them on `main`.

- Good, because it is the first rung of ADR-0303's ladder: the compiler holds that no filter,
  layer or engine pass receives such a value, so no reader downstream has a rule for one.
- Good, because the caller that holds the untrusted number (an author, a deserialiser, a
  tween) is the one that chooses what a refusal means for it, and the animation layer's
  choice, the last finite value, is already the controller's.
- Good, because the engine's arms for such a parameter and the paint walk's rule for a hidden
  filter are deleted, and a backdrop filter has no outcome that leaves its backdrop sharp.
- Bad, because every filter constructor and widget takes these types: a literal is written as
  `FilterLength::new(4.0)`, checked at compile time only in a const context, and a computed
  value through `try_new` with its error handled.
- Bad, because a value can still overflow after it is built: a product of two matrices is
  `try_multiply`, with its error handled, and a chain of transform steps that takes the map of
  its lengths past the finite range is still the engine's to refuse.

### 19. A parameter that is not finite is normalised to `Hidden`

`ColorFilter::normalized` and `ImageFilter::normalized` answer a filter or `Hidden`, and a node
whose filter is `Hidden` is skipped, as at alpha 0.

- Good, because a constructor and a widget keep their `f64` and `f32` parameters.
- Good, because a blur over a subtree, used to hide it, does not show it for one bad value.
- Bad, because it is a check after the value is built: a `ColorFilter` or an `ImageFilter`
  that holds NaN still exists, so every reader that does not go through `normalized` (the
  engine, a draw's colour filter, a deserialised layer tree) needs its own check, and the
  engine keeps the arms this record would delete.
- Bad, because `Hidden` is a third answer beside a filter and no filter: a `skip_paint` rule,
  a `PAINT` for a change between the two, and a rule for each producer and for
  `PaintContext::with_backdrop_filter`.
- Bad, because a hidden backdrop filter paints no child and leaves what is behind it sharp:
  nothing the node records can cover a backdrop another node painted.
- Bad, because an animated filter that passes one bad step hides its subtree for that frame.

### 20. A parameter that is not finite is mapped into its range

A sigma or a radius that is not a number is zero, an infinite one is the largest the engine
takes, and a matrix cell that is not finite is the identity's.

- Good, because nothing fails and nothing is skipped.
- Bad, because the mapped value is a guess: a sigma of zero shows a hidden subtree sharp, the
  largest sigma costs the most expensive pass, and the identity's cell in one place of a
  matrix is a colour nobody stated.
- Bad, because it is a check after the value is built, as option 19's is.
- Neutral, because it is the rule an alpha keeps (§8): after a clamp each alpha has one
  meaning, and NaN reads as nothing shown on `main`. A filter parameter has no such reading.

## More information

- Vello states a layer as one value with the same members, `clip`, `blend_mode`, `opacity`,
  `mask` and `filter` (`vello_common/src/draw.rs:328-342`), pushed by one call
  (`vello_gpu/src/scene.rs:687`), and its GPU backend refuses a mask.
- SwiftUI makes the group an opt-in: `compositingGroup` "makes compositing effects in this
  view's ancestor views, such as opacity and the blend mode, take effect before this view is
  rendered"
  ([compositingGroup](https://developer.apple.com/documentation/swiftui/view/compositinggroup()),
  [drawingGroup](https://developer.apple.com/documentation/swiftui/view/drawinggroup(opaque:colormode:))).
  §3 makes the group the only reading of a node's alpha and mode, and `isolated` is its
  `compositingGroup`.
- A shader mask and a backdrop filter stay paint scopes. When either becomes a field, its
  record decides its position: CSS puts a mask between the clip and the opacity.
- Revisit §7 when a group has been measured on a hardware GPU, and option 9 when a profile on
  one shows a filter group rastered again for a change of its composite alone at a cost a
  frame cannot pay.
- Revisit the linear bound of §6 if a profile shows the over-report of a stored bound costing
  damage: the tighter form keeps the largest sigma and the count of filters beside the bound
  and evaluates the renderer's reach where the chain is read.
- Revisit option 6 when a catalog widget needs an effect whose inputs are not a chain.
