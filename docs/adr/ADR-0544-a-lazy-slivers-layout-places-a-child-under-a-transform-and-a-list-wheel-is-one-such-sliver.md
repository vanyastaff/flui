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
  [ADR-0437](ADR-0437-a-transform-with-a-perspective-row-draws-its-subtree-into-an-offscreen-in-its-own-space.md)
  §1 and §2 (the flattened map of a transform, and the offscreen a perspective row costs),
  [ADR-0453](ADR-0453-lazy-children-are-requested-by-a-typed-key.md) §1, §4 and §5 (the lazy key,
  its semantic place and the view key that keeps an item's state),
  [ADR-0265](ADR-0265-pinned-lazy-children-and-the-focusable-list.md) (a pinned child outside the
  window is published and neither painted nor hit),
  [ADR-0483](ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md)
  §2 (a kept semantics subtree may move by a translation alone),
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
| Cost of the seam for a child without a transform | one flag test per reader, no byte in `RenderState` | the size assertion beside `RenderState`; `list_10k_scroll_one_screen` and `app_start` unchanged |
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
   stays with what the object shows: a part of `SliverParts` gains an opacity, and consecutive parts
   of one opacity share a group. Presented nodes read it from the paint order, as today.
8. **A slot is visited once.** `last_child_paint_orders` may hold a slot more than once. The
   input-region walk, the presented-node walk and `painted_before` count a slot at its *last* entry,
   the paint that lies on top, with that entry's opacity. A child without a second paint is
   unaffected. Nothing in this record paints a child twice; the rule closes the defect for whatever
   does.
9. **Slivers only.** A box's transform can change with no layout (a paint property, a motion track),
   which is why `RenderBox` keeps `apply_paint_transform`. A sliver's is a function of the scroll
   offset, which only layout sees.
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

1. *State.* A slot is an ordinary `usize` key. The view key a slot's child carries is the pair of its
   turn and its item's own key, and `find_index_by_key` is asked of the item and answered as a slot
   of the same turn, so two copies on screen (a wheel of 3) are two children with a state each and a
   reordered list keeps both.
2. *Announcement.* A slot's semantic place is its item, in a set of `count`. Of the copies in the
   window only the `count` slots nearest the centre are published, so each item is announced once. A
   pinned copy past them, which holds the focus, is published too.
3. *The range told to a platform.* A looping wheel publishes no scroll range: its offset is a
   coordinate of the run and not a position in the content. Item steps stay.
4. *Going to an item* goes to its nearest copy. `scroll_to_slot` is not offered.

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
   `exp(−v / (target − x))`, ends it on the target. Where the target lies against the velocity, or is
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
   outside 0 to 1 is clamped, one that is not a number is 1. At 0 the item is laid out, hit and
   published, as under Flutter's opacity.
5. **Its cost is stated on the trait.** A scale or a shift is a matrix. An opacity between 0 and 1 is
   a group for that item. A tilt with a perspective row is an offscreen for that item (ADR-0437 §2).
   A flat approximation by edges, as the wheel's, is the effect's to write.
6. **User code** runs inside `perform_layout`, before the sliver commits: a panic there is the
   sliver's layout panic, and the record of what it shows stays empty.

The wheel is not built from an effect: its magnifier moves neighbours, its window is wider than the
viewport and its paint order is not the list's.

