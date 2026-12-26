# ADR-0544: A lazy sliver's layout places a child under a transform, and a list wheel is one such sliver

- **Status:** Proposed (2026-12-26)
- **Date:** 2026-12-26
- **Related:** [ADR-0209](ADR-0209-nested-scroll-connection.md) §5, §6a and §9 (the wheel
  sequence, the settle it owes and `SnapPolicy`, which §4 extends) and §10 (a scroller on the
  compositor, which §1 constrains),
  [ADR-0425](ADR-0425-content-snaps-to-the-device-grid-in-its-rest-frame-and-a-transform-states-whether-it-is-moving.md)
  §2 and §6 (a transform that follows a scroll offset is at rest, and a viewport lays out at a
  whole device pixel),
  [ADR-0430](ADR-0430-a-glyph-is-a-hinted-mask-on-the-resting-device-grid-and-a-canonical-distance-field-under-motion.md)
  §1 (which glyphs a scaled item draws),
  [ADR-0437](ADR-0437-a-transform-layer-with-a-perspective-row-draws-its-subtree-offscreen-and-composites-it-through-a-per-fragment-projective-resample.md)
  §1 and §2 (the flattened map of a transform, and the offscreen a perspective row costs),
  [ADR-0453](ADR-0453-lazy-children-are-requested-by-a-typed-key.md) §1, §4 and §5 (the lazy key,
  its semantic place and the view key that keeps an item's state),
  [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) (a pinned child outside the
  window is published and neither painted nor hit),
  [ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)
  §2 (a kept semantics subtree may move by a translation alone),
  [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  §6 (the hook `present`, whose record §1 begins) and §8 (slivers move to that form last),
  [ADR-0113](ADR-0113-finite-inverse-hit-admission.md) (a transform without an admitted inverse
  is not hit), [ADR-0157](ADR-0157-native-scroll-range-actions.md) and
  [ADR-0273](ADR-0273-a-scroll-position-reaches-platforms-from-the-top-or-left-edge.md) (the scroll
  range a platform is told)
- **Sources:** `flutter/flutter@fd84ba6d` (3.50.4), paths below `packages/flutter/lib/src/`;
  `androidx/androidx@81a15b38`; [CSS Scroll Snap 1](https://drafts.csswg.org/css-scroll-snap-1/)
  and [Scroll-driven Animations 1](https://drafts.csswg.org/scroll-animations-1/); SwiftUI's
  [`visualEffect`](https://developer.apple.com/documentation/swiftui/view/visualeffect(_:)) and
  [`scrollTransition`](https://developer.apple.com/documentation/swiftui/view/scrolltransition(_:axis:transition:));
  Flutter issues cited by number; all read on 2026-12-26. FLUI's lines are at `d910733a3`.

## Context and problem statement

A list wheel draws each item under a transform that depends on where the item stands. An item
effect (a scale, a fade or a tilt by an item's place in the viewport) does the same for a list
or a grid. No sliver can state such a transform today:

| Fact | Evidence |
|---|---|
| A sliver has no hook for the step from a child to itself: the erased default composes its paint effects and the child's offset, "slivers take the default" | `crates/flui-rendering/src/traits/render_object.rs:562`, `:611-624` |
| A sliver's hit walk drops the transform its render object hands it | `_local_transform`, `crates/flui-rendering/src/pipeline/owner/hit_test.rs:743` |
| Every other reader of a child's place goes through one function of the tree, `RenderNode::apply_paint_transform`: `transform_to`, the placement of an inspected node, input regions, semantics | `storage/node.rs:686`; `pipeline/owner/geometry.rs`, `placement.rs`, `semantics.rs:1826` |
| Paint admits a child painted twice. The input-region and the presented-node walks then visit it twice and report its regions twice | `input_regions.rs:171`, `presented.rs:182`, one step per entry of `last_child_paint_orders` |
| `SnapPolicy` answers where a release rests and not where a wheel's notch goes; a notch is a distance in pixels, unrelated to an item's extent | `crates/flui-widgets/src/scroll/nested/snap.rs`, `scroll/scrollable.rs:2233` |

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
one; what a list wheel is, looping included; what one notch of a mouse wheel does to it; and what
an item effect needs beyond that.

## Decision drivers

- One source for paint, hit testing, semantics, `transform_to`, input regions and presented nodes,
  held by the pipeline and not by each render object agreeing with itself.
- A child's transform is known after layout, before any paint, and never outlives the layout that
  computed it.
- A sliver that transforms nothing pays nothing it did not pay before.
- A frame of a scrolled wheel costs what its window costs, whatever the number of items: no
  allocation, no build but of an item that comes in, no offscreen.
- One notch is one item on every host that can say what a notch is, and the wheel does not rest
  between two items on a host that cannot.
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

14. A provided method of `SnapPolicy`, eased on the scrollable's one wheel target (chosen).
15. A synthetic flick through `SnapPolicy::target`.
16. A second trait with a target in flight of its own.
17. Whole pixels of the host, then a settle.

## Decision

Chosen: 1, 5, 8, 12 and 14. The transform becomes a layout output beside the offset, so there is
nothing for a render object to forward and no second copy to disagree. The wheel is then a small
sliver over services that exist (building, keeping, pinning, revealing, publishing), and its loop
is arithmetic on a slot number.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Heap requests of a wheel's frame that scrolls and brings in no item | 0 above those of the same frame of a `SliverFixedExtentList` | the perf scenario `wheel_scroll_within_an_item`, its baseline file |
| Items laid out in a frame: viewport 216, item 32, squeeze 1.45 | at most `ceil(216 · 1.45 / 32) + 3` = 13 | `harness_wheel_lays_out_its_window_whatever_the_item_count` |
| The same counts at 10 items, 10 000 000 items and a looping wheel of 7 | equal | the same row |
| Offscreens and opacity groups of a wheel's frame | 0 and at most 3 | `a_wheel_frame_opens_no_offscreen` (engine readback suite), `harness_wheel_paints_at_most_three_opacity_groups` |
| Transforms inverted by a hit test | one per item asked, none for a sliver without transforms | `a_hit_under_a_transformed_sliver_child_carries_its_transform` |
| Cost of the seam for a child without a transform | one flag test per reader, no byte in `RenderState` | a `const` size assertion on `RenderState` the seam adds; `list_10k_scroll_one_screen` and `app_start` unchanged |
| Error of a looping wheel's item position | under 1e-4 px after any scroll the run admits | `a_looping_wheel_rests_on_the_item_at_either_end_of_its_run` |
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
}
```

1. **One write.** The transform is staged with the offset on the child's state for the pass and
   committed where the offset is (`ChildStates::commit_placement`, `subtree_arena.rs:214`), only on
   the parent's success path and under the same generation stamp. A child a later pass does not
   place has a stale stamp, and every reader already skips it. `position_child` clears a transform.
2. **Where it lives.** The tree keeps `FxHashMap<RenderId, Matrix4>` of the children placed under
   one, and the child's `RenderFlags` a bit that says it has an entry. The commit writes both,
   removal of the node drops both.
3. **One reader.** `RenderNode::apply_paint_transform` takes the child in place of its offset and
   composes the parent's step, the offset, then the transform, each step flattened (ADR-0437 §1).
   `transform_to`, `child_placement` (input regions, presented nodes, `presented_placement`) and the
   semantics walk call it and nothing else does the composition.
4. **Paint.** Where the walk splices such a child it opens a transform layer of
   `translate(origin + offset) · T` and paints the child at that layer's origin, whichever paint
   call named it. The child's recording holds no coordinate of the wheel, so a scroll replays it.
   The layer is `at_rest`: the transform follows a scroll offset, which is layout (ADR-0425 §2, the
   row of the flexible space bar's title). Glyphs under a scale that differs by axis take the
   distance field at rest too (ADR-0430 §1). Under a uniform one they are masks at a quarter of a
   pixel a step (`GlyphKey::SIZE_STEP`), so a scale ramp rasterizes each glyph once per step.
5. **Hit testing.** The walk maps the position into the child's box as it does today, then through
   the inverse of the transform on the plane (`Matrix4::unproject_to_plane`), and pushes the offset
   and the transform on the result. Without an admitted inverse the child is missed (ADR-0113). The
   object's `hit_test` names the child and no matrix. A clip of the sliver's part is in the
   sliver's space, outside the transform, and is asked first.
6. **Refusal.** A matrix with a value that is not finite is refused with `NonFinitePlacement`, and
   the child is not placed: not painted, hit or published. The object decides whether that is also
   an error of its layout.
7. **Opacity is not placement.** It moves nothing, and only paint and presented nodes read it. It
   stays with what the object shows until `present` (point 9) carries both: a part of `SliverParts`
   gains an opacity, and consecutive parts of one opacity share a group.
   Presented nodes read it from the paint order, as today.
8. **A slot is visited once.** `last_child_paint_orders` may hold a slot more than once. The
   input-region walk, the presented-node walk and `painted_before` count a slot at its *last* entry,
   the paint that lies on top, with that entry's opacity. A child without a second paint is
   unaffected. Nothing in this record paints a child twice; the rule closes the defect for whatever
   does.
9. **It is the record of ADR-0521 §6, begun for slivers.** That record gives a parent a `present` hook:
   "the matrix and the opacity each child is seen through", kept as one record that paint, hits,
   semantics and coordinates read, and run again without a layout when a paint field changes. The
   entry of point 2 is that record's matrix. A `RenderSliver` has no `present`, and slivers are the last
   family to move, so
   until then a sliver writes the entry from its layout through `place_child_under`. When the family
   moves, the body leaves the poses in its `Out`, `present` writes the same entry from them, `order`
   states the wheel's paint order, and `place_child_under` goes with the contexts it is on. The readers
   do not change. A box keeps `RenderBox::apply_paint_transform` until its family moves: its transform
   can change with no layout, which this method cannot say.
10. **A scroller off the owner thread** (ADR-0209 §10) refuses a viewport one of whose slivers
    placed a child under a transform, with a typed reason of its own: the picture there is not the
    last one moved.

### §2 A list wheel is one sliver in an ordinary viewport

```rust
// flui-objects, sliver/wheel/
/// Pure arithmetic of a wheel: which slots are in its window, and the pose of each.
pub struct WheelGeometry { /* item extent, viewport extent, diameter ratio, perspective, squeeze,
                              off-axis fraction, magnification: each a validated newtype */ }
pub struct WheelPose { pub offset: Offset, pub transform: Matrix4, pub distance: f64 }
impl WheelGeometry {
    pub fn window(&self, offset: f64, slots: usize) -> Range<usize>;
    /// `None` for an item turned out of sight.
    pub fn pose(&self, slot: usize, offset: f64) -> Option<WheelPose>;
    pub fn slot_at(&self, offset: f64) -> usize;
    pub fn offset_of(&self, slot: usize) -> f64;
}
pub struct RenderSliverWheel { /* WheelGeometry's parameters, slots, off-centre opacity, SliverParts */ }
```

Below, `e` is the item extent, `V` the viewport's extent, `s` the squeeze, `n` the count and `o`
the scroll offset.

1. **Extents.** Slot `i` is centred in the viewport at `o = i·e`. The sliver reports a scroll
   extent of `(slots − 1)·e + V`, so the range is `0 ..= (slots − 1)·e` with no padding and no
   anchor, as the carousel does it. It fills the viewport: paint and hit-test extent are `V`. When
   the leading edge is pulled past, the viewport hands scroll offset 0 and a negative overlap
   (`viewport.rs:461-466`); the sliver takes `o = scroll_offset + min(overlap, 0)` and paints from
   `min(overlap, 0)`, as a pinned header does.
2. **Its window is its own.** Slots whose flat distance from the centre is at most `V·s / 2`, and
   one more on each side, whatever the viewport's cache extent. The widget gives the viewport none.
3. **The cylinder.** An item whose flat centre is `u` from the viewport's stands at the angle
   `θ = 2·u·θmax / (V·s)`, `θmax = asin(1 / diameter ratio)` (a quarter turn below 1), on a radius
   `r = V · diameter ratio / 2`: Flutter's rule. With perspective `p`, a point `h` along the item's
   own plane from its centre lands at

   ```text
   y(h) = (r·sin θ + h·cos θ) / (1 + p·(r − r·cos θ + h·sin θ))
   ```

   which is `MatrixUtils.createCylindricalProjectionTransform` (`painting/matrix_utils.dart:553`)
   read along the main axis.
4. **An item is projected by its edges and stays affine.** Its two edges, `h = ±half its extent`,
   go where the projection puts them, and its cross axis is scaled by `1 / (1 + p·(r − r·cos θ))`
   about the viewport's middle, shifted by the off-axis fraction. The pose is a translation and a
   scale per axis. Dropped is the trapezoid inside one item: 32 px high and 100 px wide, 60° round
   at `p = 0.003` and `r = 115.56`, its two edges differ by 3 px on each side. Kept is a frame with
   no offscreen: a perspective row costs one per layer, up to twice the resolution (ADR-0437 §2),
   and a wheel shows 9 to 13 items.
5. **Out of sight** is an item whose far edge no longer projects beyond its near one: the quarter
   turn where `p` is 0, a little before it otherwise. It has no pose. It is laid out, announced only
   if it is pinned (ADR-0265), and placed flat, so that a reveal measures the way to it.
6. **The magnifier is a scale of the distance.** With `d` an item's distance from the centre in
   items and `m` the magnification, the wheel stretches the flat axis by

   ```text
   g(d) = m·d                          for |d| ≤ 1/2
   g(d) = d + sign(d)·(m − 1)/2        beyond
   ```

   and an item takes `g(d − 1/2) .. g(d + 1/2)` before it goes round the cylinder. Its scale is
   `m − (m − 1)·|d|` up to one item from the centre and 1 past it, neighbours share an edge, and
   nothing is clipped or drawn twice. This is what #131544 asks of Flutter.
7. **Rest is exact.** Within half a device pixel of a slot's offset the geometry takes that offset,
   the tolerance ADR-0209 §9 settles by. The viewport lays out at a whole device pixel (ADR-0425
   §6), so without this rule a wheel of 33.3 px items would rest a hair off, its centre item under
   a scale that differs by axis and its text a distance field.
8. **Paint order** is from the outside in, the centre item last, so it is hit first. The fade of
   the others runs from 1 at `d = 0` to the authored opacity at `|d| = 1`: the items past one share
   one group, and at most two are on the ramp.
9. **Both axes.** The geometry is written along the main and the cross axis, and reversed axes come
   from the viewport.
10. **The selected item** is `slot_at(o)`, held by the position and not by a second field: the
    widget reads it on every change of the offset, reports when the *item* changes, once, and
    before the first layout answers the controller's initial item. A child that reads it in its first
    build gets that.
11. **Failure.** An unbounded cross axis is a layout error. Every parameter is finite and in range by
    its type (`try_new`): an extent of at least one logical pixel, a perspective of 0 to 0.01, a
    diameter ratio and a squeeze above 0. A viewport of no extent shows nothing.

The facade exports the widget, `ListWheelScrollView`, and its controller; the sliver is an
implementation of it and not a sliver an application puts between others.

### §3 A looping wheel is the same sliver over a long run of slots

```rust
// flui-widgets, scroll/list_wheel/
/// How the wheel's slots name its items.
struct Turns { count: NonZeroUsize, base: i64 }
impl Turns {
    fn item(&self, slot: usize) -> usize;              // (slot − base) mod count
    fn turn(&self, slot: usize) -> i64;                // (slot − base) div count
    fn nearest(&self, item: usize, to: usize) -> usize; // the copy of `item` closest to `to`
}
const LOOP_SLOTS: usize = 1 << 31;
const LOOP_ORIGIN: usize = 1 << 30;
```

**The numbers.** A slot fits a 32-bit `usize`, wasm32's included. Item 0 of a new wheel is slot
2^30 and the initial item is `nearest` to it, negative ones included (`rem_euclid`). With 64 px
items the origin is at `2^30 · 64 = 2^36` px, where neighbouring `f64` values are `2^-16` px apart
(1.5e-5), and at the far end twice that. The pose reads `o − i·e`, so what a frame draws is off by
at most that, a thousandth of what a device pixel shows. The nearest end is 2^30 items away: at the
fling cap of 8 000 px/s and 32 px items that is `2^35 / 8000` s, 49 days of flinging one way without
a pause. There is no re-centring because there is nothing to re-centre for; at the end the wheel
stops as any list does.

**Why not two slivers around `center`.** The arithmetic does not close, for two reasons.
*The window.* Take Flutter's picker values, `V = 216`, `e = 32`, `s = 1.45`, diameter ratio 1.07:
`θmax` is 69.2° and the window `V·s / 2 = 156.6` px each way. With the anchor at 0.5 the forward
sliver's origin is at `c = 108 − o`. At `o = −140` it is at 248, past the viewport's 216, so the
viewport hands that sliver a remaining paint extent of 0 (`viewport.rs:415-416`) and it paints
nothing. Item 0 is then 140 flat px from the centre, inside the window, 61.8° round, and projects to
86 px below the centre: on screen, and owned by a sliver that is not.
*The seam.* Item 0 is centred on the seam, so half of it lies on the other sliver's side, where the
hit gate (`0 <= main < hit_test_extent`) gives the press away. Shifting the anchor by half an item,
to `0.5 − e / (2V)`, makes it depend on the viewport's size and mends the second reason only.

**What an item's copies share.**

1. *State.* A slot is an ordinary `usize` key. Where items have view keys, a slot's child carries the
   pair of its turn and its item's own key, and `find_index_by_key` is asked of the item and answered as a slot
   of the same turn, so two copies on screen (a wheel of 3) are two children with a state each and a
   reordered list keeps both.
2. *Announcement.* A slot's semantic place is its item, in a set of `count`. Of the copies in the
   window only the `count` slots nearest the centre are published, so each item is announced once. A
   pinned copy past them, which holds the focus, is published too.
3. *The range told to a platform.* A looping wheel publishes no scroll range: its offset is a
   coordinate of the run and not a position in the content. Item steps stay.
4. *Going to an item* goes to its nearest copy. The wheel saves its item for restoration, not its
   offset,
   since a changed base gives an old offset another item.

**A change of the count keeps the slot.** The offset does not move. The new `base` is the one for
which the selected slot keeps its turn and names the selected item: by its key where the builder can
find it, else the same index, clamped. A run in flight is still aimed at a slot. The base is the
only state the loop has, and it lives in the widget's state.

A count of 0 has no slots and is not `Turns`; a count above 2^30 does not loop, with a diagnostic.

### §4 One notch is one target of the snap policy

```rust
// flui-widgets, on the open trait
pub trait SnapPolicy: Debug {
    /* target, target_from */
    /// The target `steps` away from `from`, or `None` where a step is a distance in pixels.
    fn step(&self, metrics: &ScrollMetrics, from: f64, steps: i32) -> Option<f64> { None }
    /// How a release travels to its target.
    fn travel(&self) -> SnapTravel { SnapTravel::Spring }
}
#[non_exhaustive]
pub enum SnapTravel { Spring, Coast }
```

`WheelSnap` answers `step` with the item boundary that many away in the direction asked, also from
between two items: from 3.6, one forward is 4. `PageSnap`, `AnchorSnap`, `CarouselSnap` and the
dismissible's policy keep `None`, and a scrollable under them scrolls a notch as today.

1. **One target.** `wheel_claim` already keeps the target in flight (`WheelMotion`, with the run
   that serves it) and counts from it while that run is live, else from the pixels shown. `step` is
   asked from that base, and its answer becomes the target, eased by the same 150 ms run. Two
   notches in 100 ms are two items. A drag, a programmatic scroll or a replaced scrollable retires
   the run, and with it the base.
2. **Keys and assistive steps ask the same method.** Today they derive the next target by a flick of
   1 000 px/s from where a release would rest (`scrollable.rs:1596`, `:2017-2040`). Under a policy
   whose `target` follows a fling to its natural end that flick is many items, and a second key press
   while the first still runs names the target the first is heading for. An arrow and an assistive
   item step ask `step(.., ±1)` from the target in flight. PageUp, PageDown and Space take the
   policy's `target` at rest one page away. A policy that answers `None` keeps the flick.
3. **How a packet becomes steps.** One function, after the axis and Shift have been resolved once:

   | Packet | Ask |
   |---|---|
   | unit `Detents`, any precision | that many steps, fractions carried |
   | precision `Notched` in `Lines` or `Pixels` | one step, by its sign: the magnitude holds the host's acceleration |
   | anything else | not a step: pixels, then the settle below |

   Fractions add up until a whole step is there, within 1/240 of a detent (the unit is 1/120, whose
   sum in `f64` is not whole). The packet that adds a fraction is consumed. A reversal, another
   device, the end of the latch or a retired base drops what was carried, and a step that would not
   leave the extent is passed on as today and carries nothing.

   | Host | Sends | Under a wheel |
   |---|---|---|
   | Windows, `WM_MOUSEWHEEL` | `Detents`: whole `Unknown`, fractional `Precise` (`input/assembly/wheel.rs:59-88`) | steps; a high-resolution wheel steps once per whole detent |
   | Windows, precision touchpad | `Pixels`, `Precise`, phases (`windows/direct_manipulation.rs:1270-1284`) | scrolls, settles at its end |
   | macOS, wheel | `Lines`, `Notched` (`apple/wheel.rs:24`) | one step a packet |
   | macOS, trackpad and Magic Mouse | `Pixels`, `Precise`, phases (`:22`) | scrolls, settles at its end |
   | iOS, mouse | `Pixels`, `Notched` (`:45-49`) | one step a packet |
   | Wayland, `value120` or `discrete` | `Detents` (`linux/wayland/wire.rs:1692-1711`) | steps |
   | Wayland, wheel with neither | `Pixels`, `Notched` (`:1713`) | one step a packet |
   | Wayland, fingers | `Pixels`, `Precise` (`:1685`) | scrolls, settles at its end |
   | X11, buttons and valuators | `Detents` (`linux/x11/decode.rs:921`, `:1342-1400`) | steps; a touchpad too, since X11 reports it in fractions of a detent |
   | Android | `Pixels` or `Lines`, `Unknown` (`android.rs:1010`, `:1388-1393`) | scrolls, settles when quiet |
   | Web | `Pixels`, `Lines` or `Pages`, `Unknown` (`web/events.rs:1409`) | scrolls, settles when quiet |

   Paths are below `crates/flui-native/src/input/`. A browser and Android cannot say that a packet is
   a notch. Chrome's `WheelEvent.momentum`
   ([intent to ship](https://groups.google.com/a/chromium.org/g/blink-dev/c/GEdIlHNm7mM)) tells
   inertia and not notches, so it changes no row.
4. **A stream without phases settles when it is quiet.** Its sequence ends at the latch's idle
   deadline, 1 500 ms (ADR-0209 §5): a picker would stand between two items that long. Under a policy
   that answers `step`, the leaf settles from rest 150 ms after the last such packet, through a
   deadline on the arena's clock, as a run of the same sequence. A later packet stops that run and
   scrolls from where the content is shown; the latch's end finds the leaf at rest, or on its way,
   and starts nothing. Wear Compose waits 100 ms (`RotaryScrollable.kt:1679`, `:1815`). Ancestors the
   sequence moved still settle at its end.
5. **A fling coasts to its item.** Every snap is a spring today (`scroll_owner.rs:136-153`): 0.5 kg,
   100 N/m, 14.1 rad/s. `WheelSnap::target` is the item nearest to the natural end of the fling,
   `x + v / −ln(drag)`: 1 500 px, 47 items, for 3 000 px/s and a drag of 0.135. The spring would cover
   them at a peak near `1500 · 14.1 / e` = 7 800 px/s, faster than the finger let go. Under
   `SnapTravel::Coast` the run is a `FrictionSimulation` from the release velocity whose drag,
   `exp(−v / (target − x))`, ends it on the target, which the last tick takes exactly. Where the
   target lies against the velocity, or is
   the item it is on, the spring runs.

### §5 An item effect writes the same placement

An item effect is a pure function from an item's place in the viewport to a transform and an
opacity. It needs nothing beyond §1:

```rust
// flui-objects, sliver/item_effect.rs
pub trait ItemEffect: Debug {
    fn appearance(&self, progress: ItemProgress) -> ItemAppearance;
    fn should_relayout(&self, old: &dyn ItemEffect) -> bool;
}
#[non_exhaustive] pub struct ItemProgress { pub leading: f64, pub trailing: f64 }
#[non_exhaustive] pub struct ItemAppearance { pub transform: Option<Matrix4>, pub opacity: Option<f32> }
```

1. **Where it runs.** As the last step of the one function that decides what a lazy sliver shows
   (`sliver/band_parts.rs`: band, pinned, sticky, effect), over the placed rows. A transform is
   passed to `place_child_under` about the item's box, an opacity to its part. No hook, no context
   method and no record is added for it. The pinned and the stuck header are not asked.
2. **Progress reads layout alone:** the untransformed item in the viewport's paint window, so an
   effect that shrinks an item does not feed its own input. CSS defines a view timeline the same way
   (transforms are ignored).
3. **It changes no layout.** Scroll extent and neighbours stay. Wear's `transformedHeight` moves the
   neighbours; an effect that must do that is a sliver of its own, as the wheel is.
4. **Refusal.** A transform that is not finite hides its item and nothing else (§1.6). An opacity
   outside 0 to 1 is clamped, one that is not a number is 1. At 0 the item is not painted and is still
   laid out, hit and published: a row that fades out at the edge is the next one a screen reader asks for.
5. **Its cost is stated on the trait.** A scale or a shift is a matrix. An opacity between 0 and 1 is
   a group for that item. A tilt with a perspective row is an offscreen for that item (ADR-0437 §2).
   A flat approximation by edges, as the wheel's, is the effect's to write.
6. **User code** runs inside `perform_layout`, before the sliver commits: a panic there is the
   sliver's layout panic, and the record of what it shows stays empty.

The wheel is not built from an effect: its magnifier moves neighbours, its window is wider than the
viewport and its paint order is not the list's.

### State and its owners

| State | Owner | Ends or changes when |
|---|---|---|
| A child's transform | the render tree, beside the offset | the parent's next successful layout; the node's removal |
| What a sliver shows, with each part's opacity and clip | the sliver's `SliverParts` | its next layout, emptied when that begins |
| The wheel's pose of each item | nobody: a function of the geometry and the offset | either changes |
| The offset, and with it the selected item | `ScrollPosition` | a scroll |
| The item last reported | `ListWheelScrollView`'s state | the selected item changes |
| `Turns` (count and base) | `ListWheelScrollView`'s state | the count changes, or the wheel starts or stops looping |
| Where the wheel is heading | the scrollable's `WheelMotion` and the run it names | the run ends or is replaced |
| The fraction of a detent carried, with its device | the scrollable, beside `WheelMotion` | §4.3 |
| The quiet deadline | the leaf's scroll owner, on the arena's clock | a packet, a contact, the latch's end, the owner's retirement |

### Failure paths

| Event | Result |
|---|---|
| A sliver's layout returns an error or panics after placing children under transforms | No transform is committed. The children's stamps are those of the last good pass, and the sliver's record is empty: nothing is painted, hit or published by it |
| A child was under a transform and the next pass places it plainly | The entry goes in the same commit |
| A child is evicted, detached or moved to another parent | The node's removal drops the entry; under another parent the stamp does not match |
| A singular but finite transform | Placed. Paint shows nothing, a hit misses, the semantics rect is empty |
| A builder panics for an item | ADR-0453 §9; the item's slot stays empty on the wheel |
| A policy's `step` panics | Before the target or the sequence changed: the packet is contained as any handler's panic, and the wheel stands |
| `step` answers a value that is not finite | The packet is not handled, with the diagnostic of a target that is not finite |
| `target` answers one under `Coast` | Clamped as today, by the spring |
| The deadline fires after a contact took the wheel | The contact cancelled it; the ticket does not match |
| No vsync or arena in scope | A step behaves as a notch does there today; the settle comes at the sequence's end |
| The count drops under a run in flight | §3 for a loop. For a plain wheel the extents shrink and the run is rebuilt or clamped by the rule every scrollable has |

### What acceptance writes, and what each change rewrites

Acceptance supersedes in part, each pair of links written then:

- ADR-0209 §9 where it gives the trait `target` alone and every release a
  spring, by §4; and §5 with §6a for the one case of §4.4, a leaf whose policy steps.

It revises, with a `Revised:` line and no change of decision:

- ADR-0453 §1 and "More information", which leave a signed index to the record of a looping wheel:
  none is needed;
- ADR-0425 §2's table, which gains the row "a child a sliver places under a transform: `at_rest`".

It adds the bullets of §1 to §5 to `docs/gaps.md` ("Accepted ADR sections not built yet"), and in the
spec `render-object-coverage` rewrites: the requirement of the wheel, where the magnifier's item is
drawn once and not "in both parts"; the design of the seam, contracts 2 and 4 of the shown children
(no `transform_of`, no two-part rule); the wheel's looping and the open question about the reverse
group; the item effect's "hook".

Each change rewrites the documents that teach what it replaces:

- *The seam:* the documentation of `RenderObject::apply_paint_transform` ("slivers take the
  default") and of `HitTestContext` ("a sliver opens no scope", `context/hit_test.rs:66`), the module
  documentation of `placement.rs`, and the mapping section of `crates/flui-rendering/ARCHITECTURE.md`.
- *The wheel sliver:* the module documentation of `shown.rs` and `crates/flui-objects/ARCHITECTURE.md`.
- *The wheel widget:* "Wheel precision selects local animation policy" and the paragraph on keys
  under a snap policy in `crates/flui-widgets/ARCHITECTURE.md`; the web and Android rows of
  `platform-parity.toml` for a notch.

### What each change builds

1. **The seam** (`flui-rendering`): §1.1 to §1.6, §1.8 and §1.10's typed reason if the scroller
   exists by then. §1.8 is a defect fix and may land alone and first.
2. **The wheel sliver** (`flui-objects`, its element in `flui-view`): §2 and the opacity of §1.7.
3. **The wheel widget** (`flui-widgets`): §3 and §4, `ListWheelScrollView`, its controller,
   `WheelSnap`, the gallery page.
4. **Item effects** (`flui-objects`, the list and grid widgets): §5. It needs the seam and §1.7,
   nothing of the wheel.

### Consequences

- Good, because paint, a press, a screen reader's rectangle and an inspector cannot disagree about a
  transformed child: there is one value and one function that composes it.
- Good, because the wheel adds no viewport, no lazy key, no element and no reveal of its own, and
  item effects add nothing to the pipeline.
- Good, because a scrolled wheel records its items once: their pictures hold no place on the wheel.
- Good, because one notch is one item on Windows, macOS, iOS, Wayland and X11, and the keyboard and a
  screen reader step by the same rule.
- Bad, because an item has no trapezoid (§2.4). Next to a photograph of a drum it is flatter.
- Bad, because an item under a transform is painted wherever it lies: the test that leaves a
  subtree out of the clip (ADR-0490) does not look through a transform. A wheel's window is what it
  shows; a list with an effect paints its cache band too, 250 px each way.
- Bad, because an item whose scale changed is walked again for semantics (ADR-0483 §2 keeps a
  subtree that moved by a translation alone): with a screen reader on, a frame walks the items of the
  window.
- Bad, because on the web and Android one click of a mouse wheel still moves by its pixels, about
  three 32 px items for Chrome's 100 px, and lands on an item 150 ms after the last packet.
- Bad, because a packet in lines or pixels does not say how many clicks it holds. If a host merges two,
  the wheel moves one item.
- Bad, because a stream slower than about 7 px/s, one pixel in each quiet time, is pulled back every
  time and never leaves its item.
- Bad, because `place_child_under` is a method with an end: it goes when the slivers are written in the
  form of ADR-0521, and its two callers are rewritten then.
- Bad, because an open trait grows by two provided methods before the first release.
- Neutral, because the offset of a looping wheel is a large number. A scrollbar around one stands in
  the middle of its track; an application reads the item and not the offset.
- Neutral, because edges of a scaled item snap to device pixels in every frame of a scroll, as all
  scrolled content does, up to one pixel against the true scale.

### Confirmation

In `flui-rendering` (`tests/`):

- `a_sliver_without_the_hook_maps_its_children_as_before`,
  `a_hit_under_a_transformed_sliver_child_carries_its_transform`;
- `every_reader_of_a_placed_transform_answers_the_same_corner`: `transform_to`, an input region, a
  presented node, the semantics rect, a hit and the painted layer, over the four axis directions;
- `a_child_placed_plainly_drops_its_transform`,
  `a_failed_layout_commits_no_transform`, `a_non_finite_transform_places_no_child`;
- `a_child_painted_twice_reports_its_regions_once`, for regions, presented nodes and
  `painted_before`, at the entry on top;
- the scrolled frame of a placed child keeps its chunk:
  `a_child_whose_transform_changed_keeps_its_recording`.

In `flui-objects` (`tests/harness/wheel.rs`), the rows the requirement names:
`harness_wheel_hits_an_item_through_its_cylinder_transform_before_the_first_paint`,
`harness_wheel_hits_the_magnified_item_through_the_magnifier_transform`,
`harness_wheel_magnification_is_continuous_across_the_band_edge`,
`harness_wheel_skips_items_beyond_a_quarter_turn`, `harness_wheel_semantics_rect_follows_its_transform`,
`harness_wheel_item_across_the_band_edge_reports_its_regions_once`,
`harness_wheel_under_unbounded_constraints_is_a_layout_error`,
`harness_wheel_relays_out_when_its_item_count_changes`,
`harness_wheel_lays_out_along_the_horizontal_axis`; and those of this record:
`harness_wheel_lays_out_its_window_whatever_the_item_count`,
`harness_wheel_paints_at_most_three_opacity_groups`,
`harness_wheel_pulled_past_its_first_item_keeps_its_window`,
`harness_wheel_at_rest_draws_its_centre_item_under_no_scale` (an extent of 33.3 at a ratio of 1.5),
`harness_wheel_projects_an_items_edges_as_a_perspective_matrix_does`.
`harness_a_sliver_without_an_effect_maps_its_children_as_before` and the `harness_item_effect_*` rows
hold §5.

In `flui-widgets`, through `Tester`:

- `one_notch_of_a_mouse_wheel_moves_one_item`, `two_quick_notches_move_two_items`,
  `a_wheel_packet_steps_or_scrolls_by_its_unit_and_precision` (the packets of §4.3's table),
  `a_high_resolution_wheel_steps_once_per_whole_detent` (120 packets of 1/120, and a reversal),
  `a_notch_after_a_programmatic_scroll_steps_from_where_the_list_is`,
  `a_shifted_notch_steps_a_horizontal_wheel`,
  `a_scrollable_whose_policy_has_no_step_scrolls_a_notch_as_before` and the four tests the record of
  wheel precision names, unchanged;
- `an_arrow_key_moves_a_wheel_one_item_and_a_second_one_two`,
  `a_quiet_stream_settles_a_wheel_before_its_latch_ends`,
  `a_packet_after_a_quiet_settle_scrolls_from_what_is_shown`,
  `a_flung_wheel_never_moves_faster_than_its_release`;
- `a_looping_wheel_scrolls_past_its_last_item_to_its_first`,
  `a_looping_wheel_rests_on_the_item_at_either_end_of_its_run`,
  `a_looping_wheel_of_three_items_keeps_a_state_for_each_copy_and_announces_each_item_once`,
  `a_looping_wheel_keeps_its_item_and_its_state_when_the_count_changes`,
  `a_looping_wheel_goes_to_the_nearest_copy_of_an_item`,
  `a_wheel_child_reads_the_selected_item_in_its_first_build`,
  `a_wheel_reports_its_selected_item_once_per_change`, `a_wheel_settles_on_an_item`,
  `a_tap_on_a_wheel_item_reaches_its_detector`,
  `scrolling_a_list_with_an_item_effect_rebuilds_nothing`.

The compiler holds that no sliver states a child's transform twice: `RenderSliver` has no hook and
its context no scope for one, and `place_child_under` exists on the sliver's layout context alone.

## Pros and cons of the options

### 1. The transform is part of the placement (chosen)

- Good, because Compose's lazy layouts work this way and it has lasted: `placeWithLayer` gives a child
  a layer as it is placed, and every coordinate query and hit goes through that layer's matrix
  (`NodeCoordinator.kt:1313-1342`).
- Good, because staleness is excluded by the stamp the offset already has.
- Good, because the object's `hit_test` stays a list of children in order.
- Bad, because a change of the effect alone costs a layout of the sliver. A scroll is one anyway.

### 2. A hook, a hit-test scope and a record

- Good, because it mirrors `RenderBox` and adds no storage to the tree.
- Bad, because three implementations per sliver must agree, held by tests: `paint` opens the scope,
  `hit_test` inverts and maps a position given along and across the scroll axis, the hook composes.
  Flutter's wheel is three places that did not agree.
- Runner-up: it is the smaller change to the pipeline today. ADR-0521 §6 keeps the hook and takes away
  the three copies by storing what it answers, which is option 1 reached from the other side.

### 3. A wrapper render object per item

- Good, because boxes already carry transforms to every reader.
- Bad, because the wrapper reads the scroll offset outside layout, one listener and one repaint per
  item per frame, and paints one frame behind what layout placed. SwiftUI's `visualEffect` is this
  form with the framework's own update order under it.

### 4. A transform saved by paint

- Bad, because a press before the first paint, and one after an item turned away, reads the wrong
  matrix (#126491).

### 5. One sliver alone in a viewport (chosen)

- Good, because demand, eviction, leases, pins, reveal, semantics and the scrollable are the list's.
- Bad, because it fills its viewport: two wheels do not share one.

### 6. A box viewport with a signed key

- Good, because a signed index has no origin and no end, and a box places its children as it likes.
- Bad, because it needs what only slivers have today beside the key: a reveal, a scroll range, a
  semantics clip, a stale offset's correction; two of each from then on.
- Runner-up. It wins if item effects are struck and the two-axis viewport is built: the seam of §1
  would then serve the wheel alone.

### 7. A list with an effect

- Good, because it is no new render object. Wear Compose's picker is a scaling lazy column with a
  graphics layer per option (`material3/Picker.kt:220-284`), and an
  application may.
- Bad, because the window of a squeezed cylinder is wider than the viewport, the magnifier moves the
  neighbours, and the centre item is painted under the next one.

### 8. One sliver over 2^31 slots (chosen)

- Good, because the loop is a division, and every rule of the plain wheel holds unchanged.
- Good, because it is proven at a smaller size: Wear Compose's picker repeats its options over a run
  of 100 000 000 (`Picker.kt:454`, `:716`).
- Bad, because there is an end, 49 days away at the fling cap.

### 9. Two slivers around the centre

- Good, because `RenderViewport` has the reverse group and the offsets stay small.
- Bad, because it fails as §3 works out.

### 10. A signed index and no extents

- Good, because nothing ends.
- Bad, because an extent that is not finite goes against the rule for published geometry, and it needs
  option 6. As a third sealed `LazyKey` it would add a host and a slot variant for one widget.

### 11. A short run, re-centred

- Good, because offsets stay small.
- Bad, because each re-centring moves every resident's key and every run in flight, to save a
  precision nobody can see.

### 12. A continuous magnifier, drawn once (chosen)

- Good, because it is what #131544 asks, one child is one picture, and there is no clip.
- Bad, because an item half in the band has one size between the two, where Flutter shows a half in
  each.

### 13. A band with a clip

- Good, because it matches Flutter's picture.
- Bad, because each item at an edge is painted twice, and every reader needs a rule for which of the two
  a press, a region and a rectangle mean.

### 14. A provided method of the policy (chosen)

- Good, because the policy already owns where a scroll rests, and nothing else has to be retired when
  the target is.
- Bad, because a policy that forgets it keeps scrolling a notch in pixels, silently.

### 15. A synthetic flick

- Good, because it needs no method; keys do it today.
- Bad, because a policy that follows a fling to its end takes the flick for several items.

### 16. A second trait with its own target

- Bad, because two owners would answer where the wheel is heading, and every drag, programmatic scroll
  and replaced scrollable would have to retire both.

### 17. The host's pixels, then a settle

- Good, because it is the platform's own speed, and it is what CSS scroll snap does for a wheel.
- Bad, because one click is one to six items by host and settings (#125291).

## More information

What other frameworks do, where it shaped a rule:

- **Wear Compose's rotary input** (
  `wear/compose/compose-foundation/src/main/java/androidx/wear/compose/foundation/rotary/RotaryScrollable.kt`)
  tells two kinds of device apart: a bezel's event is an item, a crown's distance adds up to a
  threshold and settles on the closest item when it pauses. §4 is that split, taken from the packet
  instead of from the device.
- **`TransformingLazyColumn`** ([Wear lists](https://developer.android.com/training/wearables/compose/lists))
  scales and fades rows by their place and lets an effect change the measured height; §5.3 does not.
- **CSS Scroll Snap** §6.1 calls an arrow key a scroll with an intended direction, which snaps to the
  next position that way, and leaves the wheel to the browser. **Scroll-driven Animations** measure
  progress from the box without its transforms and may run off the main thread, which §1.10 gives up
  for these viewports.
- **SwiftUI** gives `visualEffect` a geometry proxy and applies the result without a layout;
  `scrollTransition` has three phases by the visible region. §5's progress is a number, from which
  phases are derived.

The defects of Flutter's wheel that §1 to §4 answer: #126491, #131544, #96427, #85504, #125291,
#88954, #25074; #38803 (children take no tap; closed without a stated cause) is pinned by the tap test.

Revisit when: a browser or Android reports a notch (one row of §4.3 changes); a scroller off the owner
thread is built (§1.10 becomes a curve per child or a refusal); a design asks for the trapezoid, which
is a perspective matrix in the same `place_child_under` at the cost of an offscreen per item.
