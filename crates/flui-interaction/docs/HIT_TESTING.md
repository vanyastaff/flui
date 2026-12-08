# Hit Testing Guide - FLUI

Hit testing records which render objects are under a pointer and how to
transform the event into each target's local coordinate space. Ordinary pointer
delivery is leaf-first, synchronous, localized per entry, and every hit target receives the
event.

A handler is invoked with a `PointerDispatch`, not a bare event: `local` is the
event rewritten into that entry's own space, `global` is the platform's own
value passed through untouched. Both use the owned `flui-platform` pointer
vocabulary, so the pair travels beside the event.
Both halves borrow values the dispatch already owns, so carrying the second one
costs no clone.

## Current ADR-0027 shape

`HitTestEntry` carries no callbacks:

- `target: RenderId`
- `transform: Option<Matrix4>` (global-to-local)
- `pointer_target: Option<PointerTarget>`
- `scroll_target: Option<ScrollTarget>` and `pan_zoom_target: Option<PanZoomTarget>`
- `metadata: Option<HitMetadata>` (an owner-local, type-erased value)
- `cursor: CursorRequest` and `mouse_annotation: Option<MouseTrackerAnnotation>`

Executable pointer callbacks do not live in render storage or hit-test entries.
Widgets register owner-local handlers through `RenderObjectContext`, render
objects store the returned `PointerTarget`, and dispatch resolves those targets
through the active `InteractionLane`.

An entry's `pointer_target` and `cursor` come from the render object's
node-wide hooks unless its `hit_test` chose them for the part hit
(`HitTestContext::set_self_hit_pointer_target`, `set_self_hit_cursor`): a
paragraph routes a hit on a link to that link's target and asks for its cursor.

## Ordinary pointer dispatch

Ordinary pointer dispatch has no stop/continue result. A `HitTestResult` is
resolved into an owner-local route, invoked leaf-first, and then released for
one-shot dispatch. `GestureBinding` uses the same resolver/invoker but caches
the resolved route from Down through Up/Cancel:

1. Down: hit test, resolve route, invoke targets, close gesture arena.
2. Move: reuse the cached route.
3. Up: invoke cached route, sweep arena, release route.
4. Cancel: invoke cached route so recognizers reject themselves, release route;
   the binding does not sweep and force a winner.

Retaining the hit targets through weak lane tickets keeps render hit-test
entries decoupled from strong callback ownership on the owner thread. If a
target unmounts after Down, new hit tests will miss it, but the active route
keeps the owner-local handler cell alive until Up/Cancel.

Recognizer attachments inside that handler are weak. Retaining a route keeps
its dispatch infrastructure available, but does not keep an unmounted
recognizer alive. Each attachment upgrades immediately before invocation;
Down admission filters do not gate a previously admitted contact's terminal tail.

Per-target panics are isolated: later targets still receive the event, cleanup
runs, then the first panic is resumed by the dispatch owner.

Localization rewrites the current position and every coalesced and predicted
sample into the same local coordinate space. Times, pointer/device identity,
kind, primary role, buttons, modifiers and sensor readings are preserved.
Coordinate conversion also preserves admitted history order and cardinality:
distinct source readings can round to the same local value without becoming
the same observation. `PointerMove::try_map_positions` changes checked positions
directly rather than passing converted histories through source admission again
([ADR-0184](../../../docs/adr/ADR-0184-coordinate-mapping-preserves-pointer-readings.md)).
The global event stays unchanged. A computed non-finite local position refuses
that transformed event (`transform_pointer_event` in `pointer/hit_test.rs`).
The mounted `pointer_delivery_preserves_source_and_sample_families` row checks
both coordinate spaces and distinct sample families.

## Scroll and pan-zoom dispatch

`EventPropagation` belongs to scroll and native pan-zoom claims. A handler may
return `Stop` to claim the event. The binding retains the admitted native source
owner through its terminal event; later updates use that owner rather than a
fresh claim walk. Ordinary pointer delivery does not use a propagation result.

Scroll delivery carries `ScrollEvent` with its checked delta unit, precision,
phase and source metadata. Pixel displacements use the checked local chord
`U(focal + delta) - U(focal)`, where `U` unprojects onto the receiving plane.
An invalid endpoint or non-finite intermediate refuses the localized event.
Lines and Pages retain their exact source counts and unit while the focal
position is localized. Page deltas resolve against the consuming viewport's actual
dimension. Line deltas currently use the widget's 53-logical-pixel fallback;
system-derived line settings await the platform preferences producer.
`scroll_claim_preserves_owned_source_units_and_phase` and
`page_scroll_resolves_against_the_actual_viewport` pin the consumer contract.
Trackpad delivery uses cumulative `PanZoomEvent` transforms. Local cumulative
pan uses `U(current_focal + pan) - U(current_focal)` independently for each
Update: routing does not infer a global starting focal. Scale and rotation
remain unchanged, and the source event retains its original cumulative pan.
The `transformed_entry_receives_local_samples_and_deltas` table distinguishes
moving focal points and checks finite, horizon and behind-plane refusal.

## Mouse enter, exit and cursor

`MouseTracker` diffs the regions under a device against the previous hit
path. It delivers all exits first, in hit-test (leaf-first) order, then all
enters in reverse hit-test order (outermost region first), then the cursor
change callback (`DeviceWork::invoke`, `pointer/mouse_tracker.rs`). The cursor
is `HitTestResult::resolve_cursor`: the first entry along the leaf-first path
whose request is `CursorRequest::Show`, with a system icon (an explicit
`CursorIcon::Default` arrow included), an application's image or no cursor
(`Cursor::Hidden`, ADR-0354 §1). `CursorRequest::Defer` leaves the choice to the
next entry; an entirely deferring path resolves to the arrow (ADR-0158). The
presentation shows the arrow where its window refuses an image.

## Transform support

`HitTestResult` maintains a transform stack. It accumulates the
GLOBAL-TO-LOCAL mapping as the walk descends, so each level must push the
INVERSE of its own forward (paint-direction) offset/matrix — prefer the
scope helpers, which invert and pop for you:

```rust
use flui_interaction::pointer::{HitTestEntry, HitTestResult};
use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset};

let mut result = HitTestResult::new();

// `with_paint_offset` takes the forward paint offset and pushes its
// inverse (negated) internally.
let _ = result.with_paint_offset(Offset::new(10.0, 20.0), |result| {
    result.add(HitTestEntry::new(RenderId::new(1)));
});
assert_eq!(result.path()[0].transform.expect("entry transform")
    .transform_point(10.0, 20.0), (0.0, 0.0));

// `with_paint_transform` takes the forward paint matrix and pushes its
// inverse internally. Refusal skips the closure and returns None.
let rotation = Matrix4::rotation_z(std::f64::consts::FRAC_PI_4);
let hit = result.with_paint_transform(rotation, |result| {
    result.add(HitTestEntry::new(RenderId::new(2)));
    true
}).unwrap_or(false);
assert!(hit);
```

`push_offset`/`push_transform` are the raw primitives underneath — they push
exactly what they are given, no inversion, and the caller is responsible for
negating/inverting before calling them. Reach for them directly only when the
scope-helper's closure shape does not fit; `with_paint_offset`/
`with_paint_transform` are correct by construction and should be preferred.

Each entry captures the current (already-inverted) transform. During dispatch
the event is unprojected onto that entry's local `z = 0` plane with
`Matrix4::unproject_to_plane`. Applying the full inverse to screen depth zero
would give the wrong point for a tilted plane under perspective. Behind-plane,
horizon, edge-on and non-finite results refuse traversal or localized delivery.
Ordinary finite affine arithmetic retains its original evaluation order;
normalized homogeneous arithmetic handles the remaining admitted range.
A paint-transform scope without an admitted finite computed inverse returns
`None` before traversal can publish an entry. Callers map refusal to a subtree
miss. Raw pushes remain the caller's responsibility (ADR-0113).

### Sliver child transforms

The sliver walk (`PipelineOwner::hit_test_subtree_impl`/
`hit_test_sliver_subtree_impl`, `crates/flui-rendering/src/pipeline/owner/hit_test.rs`)
descends through both sliver→sliver and sliver→box edges. Each edge decides
independently whether to push a child offset onto the `HitTestResult`
transform stack, governed by one rule: **push iff the position handed to the
child was moved into the child's own frame.**

- Sliver→sliver, ordinary path: the position is converted from the parent's
  main-axis coordinates into the child's via
  `sliver_hit_position_minus_paint_offset`, so it pushes.
- Sliver→sliver, override path: an override caller (the sole supplier today
  is `RenderSliverOffstage::hit_test`, a transparent passthrough) already
  hands back a sliver-local position and never repositions its child, so
  nothing is pushed — asserted by a `debug_assert!` on the child's committed
  offset being `Offset::ZERO`, so a future supplier with a nonzero offset
  fails loudly instead of silently delivering a wrong position.
- Sliver→box, both paths: `box_hit_offset_from_sliver_position` always
  decomposes the main-axis position into box-local coordinates, override or
  not, so both push.

## HitTestBehavior

`HitTestBehavior` controls whether a render object contributes itself to the hit
path and whether it blocks targets visually behind it:

- `DeferToChild`: contribute only if a child was hit.
- `Opaque`: contribute within bounds and block siblings behind it.
- `Translucent`: contribute within bounds without blocking siblings behind it.

Typical render-object hit testing still checks children before self so the path
is leaf-first.

## Ctx-level transform pushes (box protocol)

`BoxHitTestContext`'s `push_offset`/`push_transform`/`with_transform`/
`with_offset` (`crates/flui-rendering/src/context/hit_test.rs`) let a render
object record a FORWARD (paint-direction) transform before recursing into a
child via `hit_test_child`/`hit_test_child_at_layout_offset`. That push used
to feed a per-node `RawBoxHitTestContext` stack that `hit_test_raw`
(`crates/flui-rendering/src/traits/render_box.rs`) discarded when the
context went out of scope, so `RenderFractionalTranslation`
(`crates/flui-objects/src/layout/fractional_translation.rs`) and
`RenderFlow` (`crates/flui-objects/src/layout/flow.rs`) delivered
un-localized positions.

The ctx now hands its accumulated forward transform to the driver's
`HitTestChildCallback` on every `hit_test_child`/`hit_test_child_at_layout_offset`
call (`crates/flui-rendering/src/protocol/box_protocol.rs`,
`RawBoxHitTestContext::local_transform_for_driver`); the driver pushes its inverse
onto the SAME `HitTestResult` this document describes, scoped to that one
recursive call, via `with_paint_transform` — the identical mechanism the
walk already uses for `hit_test_transform` and resolved follower offsets
(`crates/flui-rendering/src/pipeline/owner/hit_test.rs`). The sliver
protocol's ctx-level stack stays a permanent no-op (main-axis position
covers its needs); its own transform-stack gap (sliver→box edges skipping
the push) was fixed separately — see "Sliver child transforms" above.

Two more gaps in the same family, found by auditing every caller of every
`hit_test_child*` variant once the mechanism above started actually
reaching the driver:

- `HitTestContext::hit_test_child_at_offset` (the box-specific convenience
  wrapper that subtracts a caller-supplied offset before delegating to
  `hit_test_child`) computed the child-local position but never pushed the
  offset it consumed — a bug in the wrapper itself, distinct from the
  `RawBoxHitTestContext`-discarded-on-scope-exit bug fixed above. Its only
  nonzero-offset caller, `RenderFractionallySizedBox::hit_test`
  (`crates/flui-objects/src/layout/fractionally_sized_box.rs`), delivered
  un-localized positions to a fractionally-sized, off-center-aligned child.
  Fixed by pushing the consumed offset unconditionally (mirroring
  `hit_test_child_at_layout_offset`): the method always moves the position
  into the child's frame, so per the rule above it must always push.
- `RenderFittedBox::hit_test` (`crates/flui-objects/src/layout/fitted_box.rs`)
  computed a child position through the inverse of its own scale/align
  matrix and called the raw `hit_test_child` directly, recording nothing —
  it has no `hit_test_transform` override (the driver-level mechanism
  `RenderTransform`/`RenderRotatedBox` use) and never pushed a ctx-level
  transform either (the mechanism `RenderFlow` uses). Fixed by wrapping the
  child call in `ctx.with_transform`, the same pattern `RenderFlow` already
  used.

## Tests

```bash
cargo nextest run -p flui-interaction hit_test_transform_admission
cargo nextest run -p flui-interaction interaction_lane
cargo nextest run -p flui-interaction resolved_route_move_invocation_allocates_no_heap_after_setup
```
