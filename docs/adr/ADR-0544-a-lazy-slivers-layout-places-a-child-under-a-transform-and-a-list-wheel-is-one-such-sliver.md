# ADR-0544: A lazy sliver's layout places a child under a transform, and a list wheel is one such sliver

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-26
- **Supersedes:** [ADR-0209](ADR-0209-nested-scroll-connection.md) in part: §9 where it gives `SnapPolicy`
  the method `target` alone and every release a spring (§4), and §5 with §6a for a leaf whose policy steps
  (§4.3); [ADR-0157](ADR-0157-native-scroll-range-actions.md), the first paragraph of the decision, for a
  wheel only (§3)
- **Related:** [ADR-0209](ADR-0209-nested-scroll-connection.md) §5, §6a, §9 (the wheel sequence, its
  settle and `SnapPolicy`, which §4 extends) and §10 (a scroller off the owner thread),
  [ADR-0157](ADR-0157-native-scroll-range-actions.md) (the position and range a scroll view publishes,
  which §3 changes for a wheel),
  [ADR-0273](ADR-0273-a-scroll-position-reaches-platforms-from-the-top-or-left-edge.md) (the edge it
  counts from),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §2, §5, §6 (rest, the ratio in layout, the viewport's whole device pixel),
  [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  §1 (the glyphs of a scaled item),
  [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  §1, §2 (the flattened map, the offscreen of a perspective row),
  [ADR-0453](ADR-0453-lazy-children-are-requested-by-a-typed-key.md) §1, §4, §5 (the lazy key),
  [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) (pinned children),
  [ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)
  §2 (a kept semantics subtree moves by a translation alone),
  [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  §6, §8 (the hook `present`; slivers move last) and
  [ADR-0113](ADR-0113-finite-inverse-hit-admission.md) (no admitted inverse, no hit)
- **Sources:** `flutter/flutter@fd84ba6d` (3.50.4), paths below `packages/flutter/lib/src/`;
  `androidx/androidx@81a15b38`; `platform/frameworks/native@4f463a6b` (Android's input reader);
  [`MotionEvent`](https://developer.android.com/reference/android/view/MotionEvent#AXIS_VSCROLL);
  [CSS Scroll Snap 1](https://drafts.csswg.org/css-scroll-snap-1/)
  and [Scroll-driven Animations 1](https://drafts.csswg.org/scroll-animations-1/); SwiftUI's
  [`visualEffect`](https://developer.apple.com/documentation/swiftui/view/visualeffect(_:));
  Flutter issues cited by number; all read on 2026-12-26. FLUI's lines are at `4685b2d98`.

## Context and problem statement

A list wheel draws each item under a transform that depends on where the item stands. An item
effect (a scale, a fade or a tilt by an item's place in the viewport) does the same for a list
or a grid. The seam of §1, the wheel sliver of §2, the wheel widget of §3 and the item effects of §5 are built. What
they were built on:

| Fact | Evidence |
|---|---|
| A sliver's layout can place a child under a transform, and the wheel and an item effect do. `RenderSliver` has no hook for the step: the erased default composes the sliver's own paint effects and the child's offset | `LayoutContext::place_child_under`, `crates/flui-rendering/src/context/layout.rs`; `RenderObject::apply_paint_transform`, `traits/render_object.rs` |
| A sliver's hit walk maps a press through the transform the child was placed under. The render object hands it none | `hit_test_sliver_subtree_impl`, `crates/flui-rendering/src/pipeline/owner/hit_test.rs` |
| The step from a child to its parent is composed in one place for coordinate queries, input regions, presented nodes and semantics; the hit walk and paint read the same entry | `RenderTree::child_step`, `crates/flui-rendering/src/storage/tree.rs` |
| Paint admits a child painted twice. The input-region walk, the presented-node walk and `painted_before` count it once, at its last paint, since the order kept for them holds a slot once | `keep_last_paints`, `crates/flui-rendering/src/pipeline/owner/paint/child_order.rs` |

Flutter's `RenderListWheelViewport` is the reference for behaviour, and its shape carries defects
that are its own:

- *The transform is a side effect of paint.* `_paintChildCylindrically` saves it into parent data
  (`rendering/list_wheel_viewport.dart:1012-1016`) and the hit test reads it (`:1074-1112`). An
  item that turned out of sight returns before the save (`:874-876`) and keeps the last one it was
  painted under. The magnifier's half saves nothing, so a magnified item is hit where its
  unmagnified copy would stand. #126491 was this design failing an assertion.
- *The magnifier is a step.* An item that meets the band is painted twice, in two scales, under
  two clips (`:917-983`): it jumps at the band's edge (#131544, open), a child with a repaint
  boundary or a Material inside breaks (#96427 and #85504, open).
- *One notch is a distance.* `_pointerSignalEventDelta` scrolls by the packet's pixels
  (`widgets/scrollable.dart:934-983`): one click moves two or three items on Linux, six on the
  web, and leaves the wheel between two (#125291 and #88954, open).
- *A looping wheel has infinite extents and raw indices.* Its semantics announce the unbounded
  index (`widgets/list_wheel_scroll_view.dart:162`), and `animateToItem(3)` from the thousandth
  turn runs back over all of them (`:278-292`).
- *Vertical only* (#25074, open), and one more lazy element, viewport and reveal beside the
  sliver ones.

Four questions: how a sliver states a transform for one child so that every reader uses the same
one; what a list wheel is, looping included; what one notch does to it; what an item effect needs.

## Decision drivers

- One source for paint, hit testing, semantics, `transform_to`, input regions and presented nodes,
  held by the pipeline and not by each render object agreeing with itself.
- A child's transform is known after layout, before any paint, and never outlives the layout that
  computed it.
- A sliver that transforms nothing pays nothing it did not pay before.
- A frame of a scrolled wheel costs what its window costs, whatever the number of items: no
  allocation, no build but of an item that comes in, and no offscreen but those of a fade the author
  asked for.
- One notch, one arrow key and one step of a screen reader move the wheel one item, and the wheel does
  not rest between two items.
- What gives a scroll offset its meaning (the item extent, the count, the loop) can change at any time
  and the wheel keeps its item.
- A looping wheel does not run out, drift or announce positions no user knows.
- An application writes an item extent and a builder, and no matrix.

## Considered options

*How a sliver states a child's transform:*

1. The transform is part of the child's placement, written in layout and composed by the pipeline
   (chosen).
2. A hook `RenderSliver::apply_paint_transform`, a transform scope in the sliver's hit-test
   context, and each object's own record read by both and by its paint.
3. A wrapper render object around each item that holds the transform as a paint property.
4. The transform saved by paint, as Flutter does.

*What the wheel is:*

5. One sliver alone in an ordinary viewport (chosen).
6. A box that is its own viewport, its children under a signed lazy key.
7. A fixed-extent list with an item effect and a snap policy, as Compose and SwiftUI build pickers.

*How it loops:*

8. The same sliver over 2^31 slots, a slot naming an item modulo the count (chosen).
9. Two slivers around the viewport's centre, one growing backwards.
10. A signed index and no extents, on option 6.
11. A short run re-centred while the wheel is idle.

*The magnifier:*

12. A continuous scale, each item drawn once (chosen).
13. A band with a clip, items at its edge drawn in two parts.

*What a notch is:*

14. A provided method of `SnapPolicy`, which every one-item move asks (chosen).
15. A synthetic flick through `SnapPolicy::target`.
16. A second trait with a target in flight of its own.
17. Whole pixels of the host, then a settle.

## Decision

Chosen: 1, 5, 8, 12 and 14. The transform becomes a layout output beside the offset, so no second copy can
disagree. The wheel is then a small sliver over services that exist (building, keeping, pinning,
publishing), and its loop is arithmetic on a slot number.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Heap requests of a wheel's frame that scrolls and brings in no item | 0 above those of the same frame of a `SliverFixedExtentList` | the perf scenario `wheel_scroll_within_an_item`, its baseline file |
| Items laid out in a frame: viewport 216, item 32, squeeze 1.45 | at most `ceil(216 · 1.45 / 32) + 3` = 13 | `harness_wheel_lays_out_its_window_whatever_the_item_count` |
| The same counts at 20 items, 10 000 000 items and the run of a looping wheel | equal | the same row |
| Offscreens of a wheel's frame | none at an off-centre opacity of 1; at any other, 1 at rest and at most 3 while it scrolls | `a_wheel_frame_opens_an_offscreen_for_its_fade_alone` (engine readback suite), `harness_wheel_paints_at_most_three_opacity_groups` |
| Transforms inverted by a hit test | one per item asked, none for a sliver without transforms | the walk inverts in one place, for the child it is asked about; no count holds it yet |
| Cost of the seam for a child without a transform | one flag test per reader, no byte in `RenderState` | a `const` size assertion on `RenderState` the seam adds; `list_10k_scroll_one_screen` and `app_start` unchanged |
| Error of a looping wheel's item position | at most `e / 2^21`, half a millionth of the item extent `e`, anywhere in the run | `a_slot_and_its_offset_answer_each_other`, at either end of the run |
| Time a fling takes to rest, items up to 300 px | at most 3.2 s, and never longer than a list's fling at the same speed | `a_coasting_wheel_rests_in_bounded_time` |
| What an application writes for a looping wheel that snaps | item extent, count, builder and `.looping(true)`: no matrix, no modulo, no snap policy | the gallery page of `ListWheelScrollView` |

### §1 A child's transform is part of its placement

```rust
// flui-rendering
impl<A: Arity, PD: ParentData> LayoutContext<'_, SliverProtocol, A, PD> {
    /// Positions child `index` at `offset`, drawn under `transform` about the child's own origin.
    /// The child is laid out and measured as without it.
    pub fn place_child_under(
        &mut self, index: usize, offset: Offset, transform: Matrix4,
    ) -> Result<(), NonFinitePlacement>;
    /// The presentation's device pixel ratio, as the box context has it (ADR-0425 §5).
    pub fn device_pixel_ratio(&self) -> DevicePixelRatio;
}
impl RenderTree {
    /// The map from `child`'s space into `parent`'s, as `parent` draws it in `slot`. `content` stands
    /// in for the parent's own paint transform where a motion track moves its content. Its callers
    /// hold both nodes, so it looks neither up.
    pub(crate) fn child_step(
        &self, parent: &RenderNode, slot: usize, child: (RenderId, &RenderNode),
        content: Option<Matrix4>,
    ) -> Option<Matrix4>;
}
```

1. **One write.** The transform is staged with the offset on the child's state for the pass and
   committed where the offset is (`LentChildren::commit_placement`, `subtree_arena.rs`), only on
   the parent's success path and under the same generation stamp. A child a later pass does not
   place has a stale stamp, and paint, hits, semantics, regions and presented nodes skip it, while
   `transform_to` and the inspector go on answering its last place. `position_child` clears a transform,
   and a child laid out and not positioned keeps it, as it keeps its offset, unless another parent
   placed it last. The staged matrices are a list of the pass, borrowed from a pool, so a child without
   one costs no room for one.
2. **Where it lives.** The tree keeps `FxHashMap<RenderId, Matrix4>` of the children placed under
   one, each matrix flattened (ADR-0437 §1), and the child's `RenderFlags` a bit that says it has an
   entry. The commit writes both, removal of the node drops both.
3. **One composition.** A `&RenderNode` holds the bit and not the matrix, so the composition is
   the tree's: `child_step` answers the parent's step (or `content`), the offset, then the child's
   transform, each flattened. `transform_to`, `child_placement` (input regions, presented
   nodes, `presented_placement`), its branch for a tracked parent included, and the semantics walk call
   it, and the parent's own step, `RenderNode::paint_step`, is private to the tree. The hit walk and
   paint, which map the other way or draw, read the same entry.
4. **Paint.** Where the walk splices such a child it opens a transform layer of
   `translate(origin + offset) · T` and paints the child at that layer's origin, whichever paint
   call named it. The child's recording holds no coordinate of the wheel, so a scroll replays it: a
   child that is a repaint boundary is not painted, and an inline one, recorded with its parent, keeps
   its chunk because it draws the same.
   A node below it still measures its paint anchor from where the child is placed. The child is
   painted under no clip of its parent's (ADR-0490 leaves out what a clip hides, and does not look
   through a transform), and a block of children that holds one is not stepped over.
   The layer is `at_rest`: the transform follows a scroll offset, which is layout (ADR-0425 §2, the
   row of the flexible space bar's title). Glyphs under a scale that differs by axis take the
   distance field at rest too (ADR-0430 §1). Under a uniform one they are masks at a quarter of a
   pixel a step (`GlyphKey::SIZE_STEP`), so a scale ramp rasterizes each glyph once per step.
5. **Hit testing.** The walk maps the position into the child's box as it does today, then through
   the inverse of the transform on the plane (`Matrix4::unproject_to_plane`), and pushes the offset
   and the transform on the result. Without an admitted inverse the child is missed (ADR-0113). The
   object's `hit_test` names the child and no matrix. A child that is a sliver is mapped where it is
   painted and turned back into its own axes. A clip of the sliver's part is in the
   sliver's space, outside the transform, and is asked first.
6. **Refusal.** An offset, a matrix or a product of the two with a value that is not finite is refused
   with `NonFinitePlacement`, and the child is not placed: not painted, hit or published. The commit
   stamps it one generation behind, since a child nobody has stamped counts as placed. A later pass that
   lays the child out and names no position puts it back where this parent placed it last, and at the
   origin under no transform if another parent did. The object decides whether a refusal is also an error
   of its layout.
7. **Opacity is not placement.** It moves nothing, and only paint and presented nodes read it, the latter
   from the paint order as today. It stays with what the object shows until `present` (point 9) carries
   both: a part of `SliverParts` gains an opacity, and consecutive parts of one opacity share a group.
8. **A slot is visited once.** `last_child_paint_orders` holds a slot once, at its *last* paint, the one
   that lies on top, with that paint's opacity (the last paint that shows, where a later one is at an
   opacity of 0), so the input-region walk, the presented-node walk and `painted_before` need no rule of
   their own. A child without a second paint is unaffected. Nothing in this record paints a child twice;
   the rule serves whatever does.
9. **It is the record of ADR-0521 §6, begun for slivers.** That record gives a parent a hook `present`,
   which answers "the matrix and the opacity each child is seen through" and is kept for every reader. The
   entry of point 2 is its matrix. Slivers are the last family to move to that form; until then a sliver
   writes the entry from its layout. When they move, `present` writes the same entry, `order` states the
   wheel's paint order, and `place_child_under` goes with the contexts it is on; the readers do not
   change. A box keeps `RenderBox::apply_paint_transform` until its family moves: its transform can change
   with no layout, which this method cannot say.
10. **A scroller off the owner thread** (ADR-0209 §10) refuses a viewport one of whose slivers
    placed a child under a transform, with a typed reason of its own: the picture there is not the
    last one moved. No such scroller exists in the code yet, so the refusal is written with it.
11. **The ratio.** The sliver context answers `device_pixel_ratio()` as the box context does, with the
    same record of its readers, so a change of ratio lays the sliver out again. §2.8 is its first
    reader.

### §2 A list wheel is one sliver in an ordinary viewport

```rust
// flui-objects, sliver/wheel/
/// What an application authors: diameter ratio, perspective, squeeze, off-axis fraction and
/// magnification, each a validated newtype.
pub struct WheelShape { .. }
/// Pure arithmetic of a wheel over one viewport: which slots are in its window, and the pose of each.
pub struct WheelGeometry { .. }
/// Along the scroll axis ("main") and across it, so that a turned wheel needs no arithmetic of its own.
pub struct WheelPose { pub main: f64, pub main_scale: f64, pub cross: f64, pub cross_scale: f64, pub distance: f64 }
impl WheelGeometry {
    /// `None` for a viewport without a finite extent above zero.
    pub fn try_new(shape: &WheelShape, item_extent: WheelItemExtent, viewport: f64, cross: f64) -> Option<Self>;
    pub fn window(&self, offset: f64, slots: usize) -> Range<usize>;
    /// `None` for an item turned out of sight.
    pub fn pose(&self, slot: usize, offset: f64) -> Option<WheelPose>;
    /// The slot whose rest is nearest to `offset`.
    pub fn slot_at(&self, offset: f64, slots: NonZeroUsize) -> usize;
    pub fn offset_of(&self, slot: usize) -> f64;
}
pub struct WheelConfig { pub item_extent: WheelItemExtent, pub shape: WheelShape, pub off_center_opacity: WheelOpacity }
pub struct RenderSliverWheel { /* WheelConfig, item count, slots, demand, SliverParts */ }
```

Below, `e` is the item extent, `V` and `C` the viewport's extent along and across the scroll axis, `s`
the squeeze, `m` the magnification, `n` the count and `o` the scroll offset.

1. **Extents.** Slot `i` is centred in the viewport at `o = i·e`, whatever `V` is. The sliver reports a
   scroll extent of `(slots − 1)·e + V`, so the range is `0 ..= (slots − 1)·e` with no padding and no
   anchor, as the carousel does it; without a slot it reports 0 and shows nothing. It fills the
   viewport: paint and hit-test extent are `V`. When the leading edge is pulled past, the viewport
   hands scroll offset 0 and a negative overlap (`viewport.rs:461-466`); the sliver takes
   `o = scroll_offset + min(overlap, 0)` and paints from `min(overlap, 0)`, as a pinned header does.
2. **Its window is the items in sight**, whatever the viewport's cache extent. The widget gives the
   viewport none. An item is in sight when it has a pose (point 6) that reaches into the viewport. The
   window follows in closed form from the angle at which point 3 puts an item's centre on the viewport's
   edge, or turns it out of sight before that. Without perspective that is Flutter's window, a flat
   distance of `V·s / 2` from the centre. With it Flutter's window ends too early in a tall viewport: at
   `V` 800, a ratio of 2 and `p` 0.003 the next item would still be drawn 84 px inside the edge, 8 px
   high, so items come and go there. An item is laid out at `e` along the axis and at `C` across it,
   both tight, as a fixed-extent list's. The window grows with `s / e` as the author chose them, and not
   with the count.
3. **The cylinder.** An item whose flat centre is `u` from the viewport's stands at the angle
   `θ = 2·u·θmax / (V·s)`, `θmax = asin(1 / diameter ratio)` (a quarter turn below 1), on a radius
   `r = V · diameter ratio / 2`: Flutter's rule. With perspective `p`, a point `h` along the item's
   own plane from its centre lands at

   ```text
   y(h) = (r·sin θ + h·cos θ) / w(h),   w(h) = 1 + p·(r − r·cos θ + h·sin θ)
   ```

   which is `MatrixUtils.createCylindricalProjectionTransform` (`painting/matrix_utils.dart:553`)
   read along the main axis.
4. **The projection has no pole.** For an item large against its cylinder `w` reaches 0 as the near
   edge turns past the viewer: at `V` 800, a ratio of 0.5, `p` 0.01 and an item of 480 px the near edge
   lands at −958 px at 27° and at +739 px at 40°. Over all angles the least `w` of an item of extent
   `H = m·e` is `1 − p·(√(r² + H²/4) − r)`, so the wheel draws with
   `min(p, 1 / (2·(√(r² + H²/4) − r)))`: `w` is never below 1/2, perspective enlarges nothing more than
   twice, and every pose is finite for every admitted parameter and viewport. At
   Flutter's picker values (`V` 216, ratio 1.07, `p` 0.003) the bound acts on items above 514 px.
5. **An item is projected by its edges and stays affine.** Its two edges, `h` = ± half its extent, go
   where the projection puts them. Its cross axis is scaled by `k / w(0)`, `k` the magnifier's
   scale (point 7), about the line `x₀ = C·(1/2 − off-axis fraction)`, where Flutter puts the centre of
   both its transforms (`list_wheel_viewport.dart:1021-1047`): `x` lands at `x₀ + (x − x₀)·k / w(0)`. The
   pose is a translation and a scale per axis. Dropped is the trapezoid inside one item: 60° round at
   `p` 0.003 and `r` 115.56, the two edges of a 32 px item differ on each side by 3 px where the item is
   100 px wide, 9 at 300 and 12 at 390. Saved is an offscreen per item, up to twice the resolution
   (ADR-0437 §2): a wheel that keeps the trapezoid opens 9 to 13 a frame beside those of its fade, and
   this one opens those of its fade alone. The pixels are computed from the projection of point 3, the
   offscreens of the trapezoid from the window of point 2; those of this one are counted on a frame.
6. **Out of sight** is an item whose far edge projects no farther than its near one. `y` is a quotient of
   two linear functions of `h`, so that is one angle whatever the item's extent:
   `cos θ ≤ p·r / (1 + p·r)`. It is the quarter turn where `p` is 0, 75° at Flutter's picker values and
   45° at `V` 800 with a ratio of 2. Such an item has no pose and is not built. A pinned one is laid out
   on the flat list, so that its rectangle is finite, and announced (ADR-0265).
7. **The magnifier is a scale of the distance.** With `d` an item's distance from the centre in
   items, the wheel stretches the flat axis by

   ```text
   g(d) = m·d                          for |d| ≤ 1/2
   g(d) = d + sign(d)·(m − 1)/2        beyond
   ```

   and an item takes `g(d − 1/2) .. g(d + 1/2)` before it goes round the cylinder. Its scale is
   `k = m − (m − 1)·|d|` up to one item from the centre and 1 past it, along the axis and across it, so
   the centre item is enlarged evenly as Flutter's is. Neighbours share an edge, and
   nothing is clipped or drawn twice. This is what #131544 asks of Flutter.
8. **Rest is exact.** Within half a device pixel of a slot's offset the geometry takes that offset,
   the tolerance ADR-0209 §9 settles by. The viewport lays out at a whole device pixel (ADR-0425
   §6), so without this rule a wheel of 33.3 px items would rest a hair off, its centre item under
   a scale that differs by axis and its text a distance field.
9. **Paint order** is from the outside in, the centre item last, so it is hit first. The fade of
   the others runs from 1 at `d = 0` to the authored opacity at `|d| = 1`: the items past one share
   one group, and at most two are on the ramp. A group below an opacity of 1 is an offscreen
   (`crates/flui-engine/src/record/compositor.rs:35`); at 1 there is no group.
10. **Both axes.** The geometry is written along the main and the cross axis, and reversed axes come
    from the viewport.
11. **Failure.** An unbounded viewport or cross axis is a layout error. Every parameter is finite and
    in range by its type (`try_new`): an extent of 1 to 10 000 000 logical pixels, a perspective of 0
    to 0.01, a diameter ratio, a squeeze and a magnification of 0.01 to 100. With point 4 a pose that
    is not finite cannot arise from them; if one did, the refusal of §1.6 is the wheel's layout error,
    and it publishes nothing. A viewport of no extent shows nothing and keeps the range, so the wheel
    stands where it stood once the viewport opens again.

An item is shown, announced or absent, as every lazy sliver's child (`shown.rs:60-70`). The facade exports
the widget, `ListWheelScrollView`, and its controller; the sliver is an implementation of it and not a
sliver an application puts between others.

### §3 A looping wheel is the same sliver over a long run of slots

```rust
// flui-widgets, scroll/list_wheel/
/// What gives an offset of the wheel its meaning. One value, replaced whole and by one function.
struct WheelRun { item_extent: ItemExtent, items: Items }
enum Items {
    /// Nothing to show: the item asked for, kept until there is one.
    None { wanted: i64 },
    Once { count: NonZeroUsize },
    /// Slot `s` shows item `(s − base) mod count`, in turn `(s − base) div count`.
    Loop { count: NonZeroUsize, base: i64 },
}
impl WheelRun {
    fn slots(&self) -> usize;                           // 0, the count, or LOOP_SLOTS
    fn item(&self, slot: usize) -> Option<usize>;
    fn nearest(&self, item: i64, to: usize) -> usize;   // the slot of `item` closest to `to`
}
const LOOP_SLOTS: usize = 1 << 31;
const LOOP_ORIGIN: usize = 1 << 30;
```

**The numbers.** A slot fits a 32-bit `usize`, wasm32's included. A wheel that begins to loop stands
beside slot 2^30, and an item outside `0..n`, a negative one too, is taken by `rem_euclid`. With 64 px
items the origin is at `2^30 · 64 = 2^36` px, where neighbouring `f64` values are `2^-16` px apart
(1.5e-5), and at the far end twice that: never more than `e / 2^21`, and the pose reads `o − i·e`, so a
frame is off by at most that. The nearest end is 2^30 items away: at the fling cap of 8 000 px/s and 32 px
items `2^35 / 8000` s, 49 days of flinging one way. There the wheel stops as any list does.

**Why not two slivers around `center`.** The arithmetic does not close, for two reasons. *The window:* at
Flutter's picker values (`V` 216, `e` 32, `s` 1.45, diameter ratio 1.07) it reaches `V·s / 2 = 156.6` px
each way. With the anchor at 0.5 and `o = −140` the forward sliver begins at 248, past the viewport's
216, so the viewport hands it a remaining paint extent of 0 (`viewport.rs:415-416`) and it paints nothing.
Item 0 is then 140 flat px from the centre and projects to 86 px below it: on screen, and owned by a
sliver that is not. *The seam:* item 0 is centred on it, so half of the item lies on the other sliver's
side, where the hit gate (`0 <= main < hit_test_extent`) gives the press away; another anchor mends this
reason only.

**One rule for every change: the wheel keeps the item it is heading for.** The run and the offset are
one fact, replaced together: `WheelRun::standing_on` opens a wheel, new or given another controller, on an
item, and `succeeded_by` answers a change of the view in `did_update_view`. A controller writes the run
in one case, the item `wanted` of a wheel without items; nothing else writes a `WheelRun`. For a change of the view:

1. *The item* is the one at the target of the run in flight, a notch's, a release's or a programmatic
   one's; with none, the one nearest to the offset, with the offset's distance from it in items; with
   `Items::None`, the item `wanted`.
2. *Its new index* is where `find_index_by_key` finds it, asked with the key of the view the old builder
   gives for it. Without the callback, a key or an answer it is the same index. A plain wheel clamps
   it to the new count and a looping one takes it modulo.
3. *Its new slot.* A wheel that looped before and after keeps the slot and its turn, and takes the
   `base` under which that slot shows the item. Any other change takes `nearest(item, LOOP_ORIGIN)` or,
   in a plain wheel, the index.
4. *The offset.* Where the slot and the extent stayed, nothing moves and a run in flight goes on.
   Otherwise the offset becomes `(slot + distance) · e`, through a new `ScrollOffsetWriter::restate`
   which, as a correction of layout does, tells the nodes that describe the position and no scroll
   listener. A run in flight ends there, on its item (distance 0): one in pixels of the old extent means
   nothing now, and a pager whose viewport collapses ends its run on its page the same way
   (`scroll_owner.rs:1316-1326`). A contact goes on from the new offset. A command still waiting in the
   controller's slot has its target mapped alike.

Both are committed before the end of a run is told, so a listener reads the two that belong together.

| Change | Result |
|---|---|
| The wheel is created, or its controller is replaced | From `None { wanted }`, the controller's or the restored item. The offset is set before the first layout |
| The item extent, `e` 32 to 40 on a loop | The same slot, at `slot · 40`. The old offset would be read as slot 858 993 459 |
| The count, on a loop | The same slot and offset under a new `base` |
| The count or the order, on a plain wheel | The item, at its new index; the last one if it is gone from the end |
| The count falls to 0 | `None { wanted }` with the item; the offset is 0, and a jump to an item replaces `wanted` |
| The count grows from 0, the data arrives | The offset of `wanted` |
| `.looping` is switched | The same item, at its slot near the origin or at its index |
| A loop's count is above 2^30 | `Once`, with a diagnostic |
| The viewport's extent, 0 included | Nothing: an offset does not depend on it (§2.1) |

**The selected item** is `item(slot_at(o))`, held by the position and the run and not by a third field.
The widget reads it on every change of the offset and after each replacement of the run, and reports a
new *index* once, after the frame, as a pager does. Before the first layout it is already the initial
item, so a child that reads it in its first build gets that; without items there is none. The wheel
saves its item for restoration and not its offset.

**What an item's copies share.** A slot is an ordinary `usize` key. Where items have view keys, a slot's
child carries the pair of its turn and its item's own key, and `find_index_by_key` is asked of the item
and answered as a slot of the same turn, so two copies on screen (a wheel of 3) are two children with a
state each and a reordered list keeps both. A slot's semantic place is its item, in a set of `count`.
Every copy that is drawn is published, as what it shows: a reader that explores a wheel of 3 hears its
items again as the eye sees them again, and what is painted, hit and published stay one set.

**Going to an item** goes to its nearest copy. *Home and End* go to the first and the last item: on a loop
those of the turn the wheel is in, so from item 3 of 7 Home moves 3 back and End 3 on, and neither
leads to an end of the run. The scrollable asks its configuration for the two offsets
(`ScrollViewConfig::items`, inside the crate); one that counts no items answers the extents.

**A reveal goes to an item.** Keyboard focus and an assistive reveal move a scroll view by the hidden
part of the target's rectangle. On a wheel that asks for too little: at `V` 216, `e` 32, a ratio of 2 and
`p` 0.003, item 4 projects to 103.0..120.7 px from the centre, the reveal asks for the 12.7 px past the
edge, and `move_to` refuses a move from which the policy comes back (`scroll_owner.rs:2264-2278`). The
walk that finds what covers a target (`place_in_viewport` in `scrollable.rs`) therefore also answers
the offset at which a wheel centres the item that holds it, `slot · e`, and whether that item shows
where the wheel rests if it stops now, on the item nearest to the live offset: whole inside the
viewport, or at its centre when it is longer than that. When it does not, both reveals move to
that offset, and the scope above is asked to reveal the wheel's own rectangle, which the item is then
in the middle of. When it does, focus moves nothing here and hands on the target's rectangle, and an
assistive reveal stops a wheel in motion on its nearest item, as it stops a list. Neither decides by the
rectangle or the scroll position the request was measured at, which a move since the last frame has
made old.

**What a platform is told.** A wheel's position is an item. The adjustable node beside its viewport
(ADR-0157) carries the numeric value `selected item`, in the range `0 ..= n − 1` with a step of 1, on a
plain and on a looping wheel; an increment is one item, a value written to it goes to that item's nearest
copy. `RenderSemanticsAnnotations` derives it from the live offset and the run's numbers, with no
rebuild. The viewport's own node keeps its pixel position and extents on a plain wheel. On a
loop it carries the axis direction alone: `2^30 · e` of `2^31 · e` px is a coordinate of the run and no
position in the content. The translation publishes no position it is not given
(`accesskit_translation.rs:252-292`), the agent's `scroll_range_of` reads the missing extents as no known
end either way, and `SetScrollOffset` is not offered there.

### §4 One notch is one target of the snap policy

```rust
// flui-widgets, on the open trait
pub trait SnapPolicy: Debug {
    /* target, target_from */
    /// The target `steps` after the one nearest to `from`, or before it where negative, within the
    /// extents. `None` where a step is a distance in pixels.
    fn step(&self, metrics: &ScrollMetrics, from: f64, steps: i32) -> Option<f64> { None }
    /// How a release at `velocity` travels to `target`.
    fn travel(&self, metrics: &ScrollMetrics, velocity: f64, target: f64) -> SnapTravel {
        SnapTravel::Spring
    }
}
#[non_exhaustive]
pub enum SnapTravel { Spring, Coast }
```

`WheelSnap` answers `step` with an item's offset. `from` is rounded to its item first, so 3.6 and
3.9999999 forward are both 5: one step moves the *selected* item by one. Every other policy keeps the
defaults, and a scrollable under it scrolls a notch as today.

1. **What a move counts from.** Every one-item and one-page move has one base: *the target of a notch's
   run while that run is live, else what is shown.* `WheelMotion` holds that target already, and
   stays the only thing that does.

   | Asked by | Goes to | Moves |
   |---|---|---|
   | A notch | `step(base, ±k)` | eased over 150 ms, as a notch does today |
   | An arrow key, an increment, an assistive item step | `step(base, ±1)` | at once, as keys and assistive steps do today (`scroll_owner.rs:2358`) |
   | PageUp, PageDown, Space, an assistive page step | `target` at rest from `base` ± one page, and at least one step | at once |
   | Home, End | the ends of §3 | at once |

   | In flight when it is asked | Base |
   |---|---|
   | A notch's run | its target: two notches in 100 ms are two items, and an arrow after a notch adds one |
   | A fling, coasting or on a spring, or a programmatic run | the item nearest to what is shown. The run stops there: one arrow in a fling of 47 items goes to the next item, and not to the 48th |
   | A release's or a quiet stream's settle from rest | the item nearest to what is shown, which is where that settle goes |
   | A key's or an assistive step's | none runs: it wrote its target, so the next press counts from it |

   Whatever ends a notch's run (a drag, a programmatic scroll, a replaced scrollable, a key) retires
   `WheelMotion` by its existing rule. A policy that answers `None` keeps the flick of 1 000 px/s that
   keys and assistive steps use today (`scrollable.rs:1596`, `:2017-2040`).
2. **How a packet becomes steps.** One function, after the axis and Shift have been resolved once:

   | Packet | Ask |
   |---|---|
   | unit `Detents`, any precision | that many steps, fractions carried |
   | precision `Notched` in `Lines` or `Pixels` | one step, by its sign: the magnitude holds the host's acceleration |
   | anything else | not a step: pixels, then the settle below |

   Fractions add up until a whole step is there, within 1/240 of a detent (the unit is 1/120, whose
   sum in `f64` is not whole), and the packet that adds one is consumed. A reversal, another device, the end
   of the latch or a retired base drops what was carried. At the end of the range `step` answers the base
   itself: the wheel then leaves the packet to the enclosing scrollable, as a notch at an extent does today,
   and carries nothing.

   | Host | Sends | Under a wheel |
   |---|---|---|
   | Windows, `WM_MOUSEWHEEL` | `Detents`: whole `Unknown`, fractional `Precise` (`input/assembly/wheel.rs:59-88`) | steps; a high-resolution wheel steps once per whole detent |
   | Windows, precision touchpad | `Pixels`, `Precise`, phases (`windows/direct_manipulation.rs:1270-1284`) | scrolls, settles at its end |
   | macOS, wheel | `Lines`, `Notched` (`apple/wheel.rs:24`) | one step a packet |
   | macOS, trackpad and Magic Mouse | `Pixels`, `Precise`, phases (`:22`) | scrolls, settles at its end |
   | iOS, mouse | `Pixels`, `Notched` (`:45-49`) | one step a packet |
   | Wayland, `value120` or `discrete` | `Detents` (`linux/wayland/wire.rs:1715-1735`) | steps |
   | Wayland, wheel with neither | `Pixels`, `Notched` (`:1736-1738`) | one step a packet |
   | Wayland, fingers | `Pixels`, `Precise` (`:1702-1711`) | scrolls, settles at its end |
   | X11, buttons and valuators | `Detents` (`linux/x11/decode.rs:921`, `:1342-1400`) | steps; a touchpad too, since X11 reports it in fractions of a detent |
   | Android, mouse wheel | `Pixels` or `Lines`, `Notched` from an axis value of 1 up, `Unknown` below (`wheel_precision` in `android.rs`) | one step a packet; below 1 scrolls, settles when quiet |
   | Android, touchpad | `Pixels`, `Precise`, phases (`:1105-1146`) | scrolls, settles at its end |
   | Web | `Pixels`, `Lines` or `Pages`, `Unknown` (`web/events.rs:1409`) | scrolls, settles when quiet |

   Paths are below `crates/flui-native/src/input/`.

   *Android says what a click is.* `AXIS_VSCROLL` is documented as "the relative
   movement of the vertical scroll wheel", "normalized to a range from -1.0 (down) to 1.0 (up)". The
   input reader puts one detent there as ±1, a high-resolution wheel's part of one as a fraction
   (`CursorScrollAccumulator.cpp`), and up to 4 times that where the wheel turns faster than 15 detents a
   second (`CursorInputMapper.cpp:287`, `InputReaderBase.h:282`). FLUI multiplies by the view's scroll
   factor, marks a packet whose larger axis is at least 1 `Notched` and keeps its unit and distance: the
   sign is the step. Every scrollable on Android then eases
   such a notch over 150 ms, as on a Mac. A part multiplied past 1 is a step too. *A browser cannot say it:* Chrome's `WheelEvent.momentum`
   ([intent to ship](https://groups.google.com/a/chromium.org/g/blink-dev/c/GEdIlHNm7mM)) tells
   inertia and not notches.
3. **A stream without phases settles when it is quiet.** Its sequence ends at the latch's idle
   deadline, 1 500 ms (ADR-0209 §5): a picker would stand between two items that long. Under a policy
   that answers `step`, the leaf settles from rest `QUIET_SETTLE`, 150 ms, after the last such packet,
   through a deadline on the arena's clock, as a run of the same sequence. A later packet stops that run
   and scrolls from where the content is shown; the latch's end finds the leaf at rest, or on its way,
   and starts nothing. Wear Compose waits 100 ms (`RotaryScrollable.kt:1679`, `:1815`); the 50 ms more
   keep the slow end of a touchpad's stream in one piece. The constant is this record's choice, and the
   runs that confirm it on a browser and on Android are owed as rows of `platform-parity.toml`.
   Ancestors the sequence moved still settle at its end.
4. **A fling coasts to its item, in bounded time.** Every snap is a spring today
   (`scroll_owner.rs:136-153`): 0.5 kg, 100 N/m, 14.1 rad/s. `WheelSnap::target` is the item nearest to
   the natural end of the fling, `x + v / −ln(drag)`: 1 500 px, 47 items, for 3 000 px/s and a drag of
   0.135. The spring would cover them at a peak near `1500 · 14.1 / e` = 7 800 px/s (here `e` is
   Euler's number), faster than the finger let go.
   - *`Coast`* is a friction run that passes the target at `v₁` = 20 px/s, a third of a pixel a frame, and
     stops on it: a `BoundedFrictionSimulation` from the release velocity `v`, bounded by the target,
     with `drag = exp(−(|v| − v₁) / D)`, `D = |target − x|`. It lasts `D · ln(|v| / v₁) / (|v| − v₁)`.
     Friction that comes to rest on the target creeps instead: 10.6 s from 50 px/s to a 150 px item.
   - *`WheelSnap::travel` answers `Coast`* where the natural end lies at least one item away and the target
     ahead of the velocity, and `Spring`, as a page's, otherwise. The threshold is 64 px/s for 32 px items
     and 300 for 150. A coast takes 1.3 to 3.0 s for 32 px items and up to 3.1 s for 300 px ones, at every
     speed up to the fling cap of 8 000 px/s, where a list coasts 4.5 s.
   - The run keeps its target and its travel when the extents change under it. Rebuilt for a target
     that had to be clamped, or where a coast cannot be built, it is the spring.

### §5 An item effect writes the same placement

An item effect is a pure function from an item's place in the viewport to a transform and an
opacity. It needs nothing beyond §1:

```rust
// flui-objects, sliver/item_effect.rs
pub trait ItemEffect: Any + Debug {
    fn appearance(&self, progress: ItemProgress) -> ItemAppearance;
    fn should_relayout(&self, old: &dyn ItemEffect) -> bool;
}
#[non_exhaustive] pub struct ItemProgress { pub leading: f64, pub trailing: f64 }
#[non_exhaustive] pub struct ItemAppearance { pub transform: Option<Matrix4>, pub opacity: Option<f32> }
```

1. **Where it runs.** Where a lazy sliver shows the rows it placed, after their placement track (of the two lists
   with a sticky row, the band step of `sliver/band_parts.rs`). A transform is
   passed to `place_child_under` about the centre of the item's box, an opacity to its part. No hook, no context
   method and no record is added for it. The pinned and the stuck header are not asked.
2. **Progress reads layout alone:** the untransformed item in the viewport's paint window, so an
   effect that shrinks an item does not feed its own input. CSS defines a view timeline the same way
   (transforms are ignored).
3. **It changes no layout.** Scroll extent and neighbours stay. An effect that must move the neighbours, as
   Wear's [`transformedHeight`](https://developer.android.com/training/wearables/compose/lists), is a sliver
   of its own, as the wheel is.
4. **Refusal.** A transform that is not finite hides its item and nothing else (§1.6). An opacity
   outside 0 to 1 is clamped, one that is not a number is 1. At 0 nothing of the item is seen, and it is still
   laid out, hit and published: a row that fades out at the edge is the next one a screen reader asks for.
5. **Its cost is stated on the trait.** A scale or a shift is a matrix. An opacity between 0 and 1 is
   a group for that item. A tilt with a perspective row is an offscreen for that item (ADR-0437 §2).
   A flat approximation by edges, as the wheel's, is the effect's to write.
6. **User code** runs inside `perform_layout`, before the sliver commits: a panic there is the
   sliver's layout panic, and the record of what it shows stays empty.
7. **What an effect draws past its sliver.** A sliver with an effect reports visual overflow, as the wheel does,
   so the viewport clips it however short the content. A press is taken inside the strip the sliver has in
   the viewport: an item moved over the sliver next to it is seen there and not hit.
8. **A reveal is not solved.** Focus and an assistive reveal scroll by the hidden part of the rectangle as it is
   drawn, and the item is drawn otherwise once it has moved, so one that grows on its way in stops short of
   the edge. §3 answers this for a wheel, whose items have an offset each is centred at.

The wheel is not built from an effect: its magnifier moves neighbours, its window is wider than the
viewport and its paint order is not the list's.

### State and its owners

| State | Owner | Ends or changes when |
|---|---|---|
| A child's transform | the render tree, beside the offset | the parent's next successful layout; the node's removal |
| What a sliver shows, with each part's opacity and clip | the sliver's `SliverParts` | its next layout, emptied when that begins |
| The wheel's pose of each item | nobody: a function of the geometry and the offset | either changes |
| The offset | `ScrollPosition` | a scroll; a replacement of the run (§3) |
| `WheelRun`: the extent, the count, the loop's base, the item wanted while there is none | `ListWheelScrollView`'s state, which lends it to its controller, its `WheelSnap` and its position node | §3's table |
| The selected item | nobody: `item(slot_at(o))` | either changes |
| The index last reported | `ListWheelScrollView`'s state | the selected index changes |
| Where notches are heading | the scrollable's `WheelMotion` and the run it names | the run ends or is replaced |
| The fraction of a detent carried, with its device | the scrollable, beside `WheelMotion` | §4.2 |
| The quiet deadline, and whether the leaf owes a settle | the wheel's sequence, beside its idle deadline on the arena's clock; it names the owner that serves the leaf now, so a rebuild hands nothing over | a packet, a contact, the latch's end, the owner's retirement |

### Failure paths

| Event | Result |
|---|---|
| A sliver's layout returns an error or panics after placing children under transforms | No transform is committed. The children's stamps are those of the last good pass, and the sliver's record is empty: nothing is painted, hit or published by it |
| A child is placed plainly by the next pass, evicted, or moved to another parent | The commit or the node's removal drops the entry; under another parent the stamp does not match |
| A singular but finite transform | Placed. Paint shows nothing, a hit misses, the semantics rect is empty |
| A builder panics for an item | ADR-0453 §9; the item's slot stays empty on the wheel |
| The old builder or `find_index_by_key` panics while the run is replaced | Contained as the lazy host's own call of it; the item keeps its index |
| The extent changes under a notch, a settle, a fling or a drag | §3: a run ends on its item, a drag goes on from the same place on it |
| The extent and the count change in one rebuild, or twice before a layout | One replacement each, from the run and the offset that belong together; none waits for a layout |
| A listener that hears the run end panics | The run and the offset are already the new ones; the panic leaves after them |
| A policy's `step` or `travel` panics | Before the target or the sequence changed: the packet or the release is contained as any handler's panic. The wheel stands after a `step`, and settles by the spring after a `travel` |
| `step` answers a value that is not finite | The packet, key or action is not handled, with the diagnostic of a target that is not finite. A `target` that is not finite is clamped as today, by the spring |
| A coast whose friction cannot be built (`\|v\|` at most `v₁`, the target reached or behind) | The spring |
| The deadline fires after a contact took the wheel | The contact cancelled it; the ticket does not match |
| No animation registry in scope | A notch's step behaves as a notch does there today |
| No arena in scope, or one that admits no deadline | A stream of pixels stays where its last packet left it, until a packet, a key or a contact moves the wheel on |

### What acceptance writes, and what each change rewrites

Acceptance superseded in part, each pair of links written then:

- ADR-0209 §9 where it gives the trait `target` alone and every release a
  spring, by §4; and §5 with §6a for the one case of §4.3, a leaf whose policy steps;
- ADR-0157, first paragraph of the decision, for a wheel alone, by §3: its adjustable node ranges over items
  and not pixels, and a looping one's viewport publishes no live offset and no bounds.

It revised, with a `Revised:` line and no change of decision, ADR-0453 §1 and "More information" (they
leave a signed index to the record of a looping wheel: none is needed), ADR-0425 §2's table (a new row, "a
child a sliver places under a transform: `at_rest`") and its §5 (the sliver context has the ratio).

It added the bullets of §1.7, §1.10 and §2 to §5 to `docs/gaps.md` ("Accepted ADR sections not built yet"), and in the
spec `render-object-coverage` rewrote: the requirement of the wheel, where the magnifier's item is
drawn once and not "in both parts", a transform that is not finite cannot arise (§2.11), Android's wheel
steps, and what Home, End, a reveal, a changed extent and late data do is added; the design of the seam,
contracts 2 and 4 of the shown children (no `transform_of`, no two-part rule); the wheel's looping and the
open question about the reverse group; the item effect's "hook"; the tests named after a hook.

Each change rewrites the documents that teach what it replaces: *the seam*, the documentation of
`RenderObject::apply_paint_transform` ("slivers take the default"), of `HitTestContext` ("a sliver opens no
scope", `context/hit_test.rs:66`) and of `placement.rs`, and the mapping section of
`crates/flui-rendering/ARCHITECTURE.md`; *the wheel sliver*, the documentation of `shown.rs` and
`crates/flui-objects/ARCHITECTURE.md`; *the wheel widget*, "Wheel precision selects local animation policy"
and the paragraph on keys under a snap policy in `crates/flui-widgets/ARCHITECTURE.md`, and the web and
Android rows of `platform-parity.toml` for a notch.

### What each change builds

1. **The seam** (`flui-rendering`): §1.1 to §1.6, with `RenderTree::child_step` in place of its four
   callers' own composition, the sliver context's `device_pixel_ratio` with the relayout on a change of
   it (§1.11), §1.8, and §1.10's typed reason if the scroller exists by then. §1.8 is a defect fix and
   may land alone and first.
2. **The wheel sliver** (`flui-objects`, its element in `flui-view`): §2 and the opacity of §1.7.
3. **The wheel widget** (`flui-widgets`): §3 and §4, `ListWheelScrollView`, its controller,
   `WheelSnap`, the gallery page. With it `ScrollOffsetWriter::restate` in `flui-rendering`, the position
   told in items in `flui-objects`' `RenderSemanticsAnnotations`, and Android's `Notched` in `flui-native`.
4. **Item effects** (`flui-objects`, the list and grid widgets): §5. It needs the seam and §1.7,
   nothing of the wheel.

### Consequences

- Good, because paint, a press, a screen reader's rectangle and an inspector cannot disagree about a
  transformed child: there is one value and one function that composes it.
- Good, because the wheel adds no viewport, no lazy key and no element kind, item effects add nothing to
  the pipeline, and a scrolled wheel keeps the recordings of its items.
- Good, because one notch is one item on Windows, macOS, iOS, Android, Wayland and X11, and a text scale,
  a rotation or data that comes late leaves the wheel on its item.
- Bad, because an item has no trapezoid (§2.5). Next to a photograph of a drum it is flatter.
- Bad, because an item under a transform is painted wherever it lies: the test that leaves a
  subtree out of the clip (ADR-0490) does not look through a transform. A wheel's window is what it
  shows; a list with an effect paints its cache band too, 250 px each way.
- Bad, because an item whose scale changed is walked again for semantics (ADR-0483 §2) in every frame
  while a screen reader is on.
- Bad, because on the web one click of a mouse wheel still moves by its pixels, about three 32 px items for
  Chrome's 100 px, and lands on an item 150 ms after the last packet. A stream slower than about 7 px/s,
  one pixel in each quiet time, never leaves its item.
- Bad, because a packet in lines or pixels does not say how many clicks it holds. If a host merges two,
  the wheel moves one item.
- Bad, because a wheel whose item extent changes while it spins arrives at once, and a looping wheel
  shorter than its window is read out with its repeats.
- Neutral, because the offset of a looping wheel is a large number. A scrollbar around one stands in
  the middle of its track. The web's parallel DOM (ADR-0255), which places a scroller by its published
  position, has none for it and moves it by its adjustable node.
- Neutral, because edges of a scaled item snap to device pixels in every frame of a scroll, as all
  scrolled content does, up to one pixel against the true scale.

### Confirmation

In `flui-rendering` (`tests/`): `a_sliver_that_places_no_child_under_a_transform_maps_its_children_as_before`,
`a_hit_under_a_transformed_sliver_child_carries_its_transform`,
`every_reader_of_a_placed_transform_answers_the_same_corner` (`transform_to`, an input region, a presented
node, also below a parent moved by a motion track, the semantics rect, a hit and the painted layer, over the
four axis directions), `a_child_placed_plainly_drops_its_transform`,
`a_failed_layout_commits_no_transform`, `a_non_finite_transform_places_no_child`,
`a_child_painted_twice_reports_its_regions_once` (regions, presented nodes and `painted_before`, at the entry
on top), `a_sliver_that_read_the_ratio_is_laid_out_again_when_it_changes`,
`a_child_whose_transform_changed_keeps_its_recording`,
`a_child_a_clip_hides_only_at_its_untransformed_place_is_painted`,
`a_block_of_hidden_children_is_not_stepped_over_when_a_transform_brings_one_in`,
`a_block_learned_where_nothing_shows_holds_no_child_under_a_transform`,
`a_sliver_past_the_clip_is_painted_when_a_transform_brings_its_child_in`,
`a_paint_anchor_is_measured_through_the_place_of_a_transformed_child` and, with the scroller off the owner
thread, `a_viewport_with_a_transformed_sliver_child_is_refused`.

In `flui-objects` (`tests/harness/wheel.rs`), the nine `harness_wheel_*` rows the spec names for the wheel,
and those of this record: `harness_wheel_lays_out_its_window_whatever_the_item_count`,
`harness_wheel_paints_at_most_three_opacity_groups`,
`harness_wheel_pulled_past_its_first_item_keeps_its_window`,
`harness_wheel_without_items_has_no_extent_and_shows_nothing`,
`harness_wheel_at_rest_draws_its_centre_item_under_no_scale` (an extent of 33.3 at a ratio of 1.5),
`harness_wheel_magnifies_its_centre_item_evenly_on_both_axes`,
`harness_wheel_projects_an_items_edges_as_a_perspective_matrix_does`,
`harness_wheel_poses_are_finite_and_ordered_for_every_admitted_geometry` (the item of §2.4 through each
degree among them). `harness_a_sliver_without_an_effect_shows_its_items_as_laid_out` and the
`harness_item_effect_*` rows hold §5.

In `flui-native`: `an_android_wheel_packet_of_a_whole_detent_is_notched`, and a fraction of one is not.

In `flui-widgets`, through `Tester`:

- *steps:* `one_notch_of_a_mouse_wheel_moves_one_item`, `two_quick_notches_move_two_items`,
  `a_wheel_packet_steps_or_scrolls_by_its_unit_and_precision` (the packets of §4.2's table),
  `a_high_resolution_wheel_steps_once_per_whole_detent` (120 packets of 1/120, and a reversal),
  `a_shifted_notch_steps_a_horizontal_wheel`,
  `a_scrollable_whose_policy_has_no_step_scrolls_a_notch_as_before`,
  `a_step_that_panics_or_is_not_finite_leaves_the_wheel_where_it_stands`, and the four tests the record of
  wheel precision names, unchanged;
- *what a move counts from:* `an_arrow_key_moves_a_wheel_one_item_and_a_second_one_two`,
  `a_step_counts_from_the_notches_target_and_else_from_the_item_shown` (a notch, an arrow and an assistive
  step, each during a notch, a fling of 47 items, a programmatic run and a quiet settle),
  `home_and_end_go_to_the_first_and_last_item_of_a_looping_wheels_turn`;
- *settling:* `a_quiet_stream_settles_a_wheel_before_its_latch_ends`,
  `a_packet_after_a_quiet_settle_scrolls_from_what_is_shown`, `a_contact_before_a_quiet_settle_cancels_it`,
  `a_wheel_settles_on_an_item`, `a_coasting_wheel_rests_in_bounded_time` and never moves faster than its
  release, at both sides of the threshold for 32, 64, 150 and 300 px;
- *the run:* `a_wheel_keeps_its_item_when_its_extent_changes` (32 to 40, plain and looping: at rest, in
  a notch, a fling and a drag),
  `a_wheel_whose_items_arrive_late_stands_on_its_initial_item` (0 to 7, 7 to 0 to 7, a jump while it is
  empty), `a_looping_wheel_keeps_its_item_when_its_extent_count_or_loop_changes`,
  `a_wheel_follows_its_items_key_when_the_order_changes`, `a_restored_wheel_stands_on_its_item`;
- *the loop:* `a_looping_wheel_scrolls_past_its_last_item_to_its_first`,
  `a_slot_and_its_offset_answer_each_other` (at either end of the run),
  `a_looping_wheel_of_three_items_keeps_a_state_for_each_copy`,
  `a_looping_wheel_of_three_items_announces_each_copy_as_its_item`;
- *reveals and the published position:* `focus_on_a_cut_off_wheel_item_centres_it` and
  `an_assistive_reveal_centres_a_cut_off_wheel_item` (item 4 of §3's example, plain and looping),
  `a_wheel_publishes_its_item_and_a_looping_one_no_pixel_position`;
- *the widget:* `a_wheel_child_reads_the_selected_item_in_its_first_build`,
  `a_wheel_reports_its_selected_item_once_per_change`, `a_tap_on_a_wheel_item_reaches_its_detector`,
  `scrolling_a_list_with_an_item_effect_rebuilds_nothing`.

The compiler holds that no sliver states a child's transform twice: `RenderSliver` has no hook and
its context no scope for one, and `place_child_under` exists on the sliver's layout context alone.

## Pros and cons of the options

### Options 1 to 4: how a sliver states a child's transform

- **1, part of the placement (chosen).**
  Good, because Compose's lazy layouts work this way and it has lasted: `placeWithLayer` gives a child a
  layer as it is placed, and every coordinate query and hit goes through that layer's matrix
  (`NodeCoordinator.kt:1313-1342`); staleness is excluded by the stamp the offset already has.
  Bad, because a change of the effect alone costs a layout of the sliver. A scroll is one anyway.
- **2, a hook, a hit-test scope and a record.**
  Good, because it mirrors `RenderBox` and adds no storage to the tree. Runner-up: it is the smaller change
  to the pipeline today.
  Bad, because three implementations per sliver must agree, held by tests: Flutter's wheel is three
  places that did not. ADR-0521 §6 keeps the hook and takes away the copies by storing what it answers,
  which is option 1 reached from the other side.
- **3, a wrapper render object per item.**
  Good, because boxes already carry transforms to every reader.
  Bad, because the wrapper reads the scroll offset outside layout, one listener and one repaint per item
  per frame, and paints one frame behind what layout placed. SwiftUI's `visualEffect` is this form with
  the framework's own update order under it.
- **4, a transform saved by paint.**
  Good, because it needs no change to the pipeline.
  Bad, because a press before the first paint, and one after an item turned away, reads the wrong matrix
  (#126491).

### Options 5 to 7: what the wheel is

- **5, one sliver alone in a viewport (chosen).**
  Good, because demand, eviction, leases, pins, semantics and the scrollable are the list's.
  Bad, because it fills its viewport: two wheels do not share one.
- **6, a box viewport with a signed key.**
  Good, because a signed index has no origin and no end, and a box places its children as it likes.
  Bad, because it needs a second form of what only slivers have: a scroll range, a semantics clip, the
  correction of a stale offset. It wins if item effects are struck and the two-axis viewport is built: the
  seam of §1 would then serve the wheel alone.
- **7, a list with an effect.**
  Good, because it is no new render object. Wear Compose's picker is a scaling lazy column with a graphics
  layer per option (`material3/Picker.kt:220-284`), and an application may build one.
  Bad, because the window of a squeezed cylinder is wider than the viewport, the magnifier moves the
  neighbours, and the centre item is painted under the next one.

### Options 8 to 11: how it loops

- **8, one sliver over 2^31 slots (chosen).**
  Good, because the loop is a division and every rule of the plain wheel holds unchanged. Wear Compose's
  picker proves it at a smaller size, a run of 100 000 000 (`Picker.kt:454`, `:716`).
  Bad, because there is an end, 49 days away at the fling cap, and because an offset is large and means
  nothing without its run: §3's one function is the price.
- **9, two slivers around the centre.**
  Good, because `RenderViewport` has the reverse group and the offsets stay small.
  Bad, because it fails as §3 works out.
- **10, a signed index and no extents.**
  Good, because nothing ends.
  Bad, because an extent that is not finite goes against the rule for published geometry, and it needs
  option 6. As a third sealed `LazyKey` it would add a host and a slot variant for one widget.
- **11, a short run, re-centred.**
  Good, because offsets stay small.
  Bad, because each re-centring moves every resident's key and every run in flight, to save a precision
  nobody can see.

### Options 12 and 13: the magnifier

- **12, a continuous scale, drawn once (chosen).**
  Good, because it is what #131544 asks, one child is one picture, and there is no clip.
  Bad, because an item half in the band has one size between the two, where Flutter shows a half in each.
- **13, a band with a clip.**
  Good, because it matches Flutter's picture.
  Bad, because each item at an edge is painted twice, and every reader needs a rule for which of the two a
  press, a region and a rectangle mean.

### Options 14 to 17: what a notch is

- **14, a provided method of the policy (chosen).**
  Good, because the policy already owns where a scroll rests, and notches, keys and assistive steps get
  one answer.
  Bad, because a policy that forgets it keeps scrolling a notch in pixels, silently.
- **15, a synthetic flick.**
  Good, because it needs no method; keys do it today.
  Bad, because a policy that follows a fling to its end takes the flick for several items.
- **16, a second trait with its own target.**
  Good, because `SnapPolicy` stays as it is.
  Bad, because two owners would answer where the wheel is heading, and every drag, programmatic scroll and
  replaced scrollable would have to retire both.
- **17, the host's pixels, then a settle.**
  Good, because it is the platform's own speed, and what CSS scroll snap does for a wheel.
  Bad, because one click is one to six items by host and settings (#125291).

## More information

- **Wear Compose's rotary input** (`androidx/wear/compose/foundation/rotary/RotaryScrollable.kt`)
  tells two kinds of device apart: a bezel's event is an item, a crown's distance adds up to a
  threshold and settles on the closest item when it pauses. §4 is that split, taken from the packet
  instead of from the device.
- **CSS Scroll Snap** §6.1 calls an arrow key a scroll with an intended direction, which snaps to the
  next position that way, and leaves the wheel to the browser. **Scroll-driven Animations** measure
  progress from the box without its transforms and may run off the main thread, which §1.10 gives up.

The defects of Flutter's wheel that §1 to §4 answer: #126491, #131544, #96427, #85504, #125291,
#88954, #25074; #38803 (children take no tap; closed without a stated cause) is pinned by the tap test.

Revisit when: a browser reports a notch (one row of §4.2 changes); a scroller off the owner
thread is built (§1.10 becomes a curve per child or a refusal); a design asks for the trapezoid, which
is a perspective matrix in the same `place_child_under` at the cost of an offscreen per item.

## Questions the owner answered

The record was accepted with each recommendation below.

1. **Is a magnified item drawn once, at one size, and not in two halves as Flutter draws it?**
   Recommended: yes. The user sees an item grow smoothly as it comes to the centre, instead of one cut by
   the edge of the magnified band with a large half and a small half.
2. **May an item lose the trapezoid of perspective?** Recommended: yes. The user sees items that shrink and
   crowd together toward the edges but keep parallel sides, 3 px a side from Flutter's picture for a
   100 px item near the edge and 12 px for one of 390 px; keeping it costs 9 to 13 offscreens in every frame.
   Both numbers are computed and not yet measured (§2.5).
3. **Does the open trait `SnapPolicy` gain `step` and `travel` before the first release?** Recommended: yes,
   both with a default. The user of a wheel sees one item per click or key and a fling that glides to its
   item within about 3 s; every other scrollable stays as it is.
4. **Does a wheel tell assistive technology its position in items, and a looping one no scroll range?**
   Recommended: yes, an exception to ADR-0157 for wheels. The user of a screen reader hears "3 of 7" and steps
   by one item, instead of a position in a run of two thousand million.
