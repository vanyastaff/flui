# flui-widgets architecture

The user-facing widget catalog: configuration objects over the `flui-objects`
render catalog, plus the stateful widgets that own gesture, focus, routing and
overlay behavior. Layer rules, dependency direction, and the crate's place in
the workspace DAG live in [`docs/architecture.md`](../../docs/architecture.md)
and this crate's `[package.metadata.flui]` tier; this file records the rules
that hold across the crate and then, one area at a time, the design of each
widget family that would otherwise read as drift.

Cross-crate protocol decisions belong in an ADR (`docs/adr/`). What belongs
here is a decision local to this crate: a widget's internal shape, a callback
bound, a payload type.

The areas follow the crate's modules: layout and paint, controls, images, icons,
motion, semantics, gestures, drag and drop, context menus, focus and keyboard,
text, forms, scrolling, reorderable lists and swipe rows, the overlay, the
navigator, the router, heroes, and the app shell with localization.

## Crate-wide rules

### One public path

Every top-level module is private, and the crate root re-exports each public item once:
`flui_widgets::Padding`, never `flui_widgets::layout::Padding`, as Flutter's `widgets.dart` is
one flat library. `particles` is the one namespace the root keeps whole (its configuration
vocabulary — `Sprite`, `Coverage`, `MAX_CAPACITY` — would crowd the catalog), and the root does
not also flatten its items. A type another crate owns is not re-exported: a semantics role, a
pointer event, a layout enum or a render delegate is reached from its owner (`flui::semantics`,
`flui::interaction`, `flui::rendering`, `flui::painting`), and the `prelude` imports the ones an
app author needs from their owning crates. The widgets `flui-view` defines beside their element
state (`LayoutBuilder`, `SliverList`, `SliverGrid`, `FutureBuilder`, `StreamBuilder` and its
snapshot vocabulary) are catalog items, re-exported at the root. The doc-hidden seams are
`__private` (the catalogs' `node`, form-field core, flight seat), `__derive` (what
`#[derive(Routable)]` expands to calls of, the `RoutePath`, `RoutePathRef` and
`RouteParseError` it names, and the `ParseFailure` and `NestSite` that `Routable`'s hidden methods
name) and the `testing`-only `__test_access`.

### Module layers

The crate is one crate with a declared import direction between its top-level
modules. Non-test code of a module names only modules in lower layers, and
modules in one layer name none of each other, following root re-exports
(`crate::SizedBox`) and the `prelude` and `__private` relays back to the module
that owns each name. The layers, bottom to top:

1. `support`, `localization`, `widget_state`, `anchored_box`
2. `layout`, `paint`, `clip`, `semantics`, `stack`, `wrap`, `physical_model`,
   `container`, `value_listenable_builder`, `async_builders`, `observe`
3. `flex`, `image`, `transitions`, `overlay`, `magnifier`
4. `animated`
5. `motion`
6. `interaction`
7. `controls`
8. `text`, `scroll`, `navigator`
9. `popup_menu`
10. `router`, `context_menu`, `menu_anchor`
11. `swipe`, `reorderable`
12. `icon`, `app`, `form`
13. `__test_access`

`#[cfg(test)]` code is exempt, as dev-dependencies are between crates: the
tests build fixtures from widgets of any layer (`Column` under the overlay
tests, `SizedBox` under the clip and paint tests).

`interaction` sits above `overlay`, `animated`, `stack` and `clip` because
`Draggable` is a composite that inserts its feedback into the `Overlay`. The
focus widgets (`Focus`,
`Actions`, `Shortcuts`) live in `interaction` too; they import each other in
a cycle, so they can become a node of their own only after they move together
into one module.

`motion` sits in a layer of its own directly above `animated`: `Animate`
composes the explicit transitions (`transitions`) and binds its progress to the
ambient `VsyncScope` (`flui_view::environment`); nothing below names an effect, and the
widgets that will play a `Transition` per child (a switcher, a list) sit above
it. `Shimmer` and `Skeleton` live in `motion` too: the shimmer effect and the
placeholders share one band, and the shimmer binds its phase the same way.

The animated lists live in `scroll`, not `animated`: each plays a
`Transition` per item (`motion`) inside a lazy sliver, so they sit above both.

`router` sits in a layer of its own above `navigator` and below `app`: the
`Router` builds a `Navigator` and places its pages on it (and wraps each page
in `Semantics`), and `WidgetsApp::router` roots an app in a `Router`. The
derive's helpers (`router::__derive`) live in `router` too, beside the trait
they serve.

`context_menu` shares that layer: `ContextMenuArea` mounts the
`GestureAlternatives` of `interaction` and shows its menu as a `PopupRoute`
of `navigator`. So does `menu_anchor`: `MenuAnchor` opens the same menu
(`popup_menu`) from the handle its builder gets, as a `PopupRoute` of
`navigator`.

`swipe` sits in a layer of its own above them: `Dismissible` and
`SwipeActions` drag their content with `AnchoredDrag` (`scroll`), and a swipe
row composes `ContextMenuArea` for its theme-free menu.

`reorderable` shares the `swipe` layer: a reorderable row composes
`ContextMenuArea` for its moves, `Draggable` and `DropTarget` (`interaction`)
for its drag and `ListView` or `GridView` (`scroll`) for its rows.

`form` sits in the top widget layer beside `icon` and `app`: a text form
field composes `RawTextField` (`text`), a `Focus` wrapper (`interaction`) and
the error line's `Column` and `Semantics`, and nothing below names a form.
The clipboard intents live in `interaction`, not `text`, so the
`DefaultFocusTraversal` that `app_root` installs can bind them without naming
the text module that answers them.

No program checks the list (ADR-0371): a reader of a change holds it. A new
module takes a place in the list above, and a move that changes the direction
edits the list in the same change, which is where it is reviewed (ADR-0081 §5).

### Integration tests

Most integration tests are modules of one binary (`tests/main.rs`); the few that need a
process of their own are `[[test]]` targets of `Cargo.toml`. The scenario functions in
`tests/*.rs` are mostly rows of the capability-family tables in `tests/contracts.rs`, and a
few files keep a table of their own (`tests/router.rs`, `tests/url_owner.rs`,
`tests/controller_labels.rs`): one `#[test]` per family, each row run in turn through
`run_cases` and every failing row named in the panic message. The test names cited in this
document are those row names or plain test names; find one with `rg <name> tests/ src/`.

### Event callback phase boundary

`InteractiveViewer`, `PopScope`, `AnimatedSize`,
`Dismissible`, `Draggable` and `PageView` event setters receive `EventContext`
(ADR-0086), and so do `CallbackShortcuts` bindings and `Action::invoke`, which
run inside the key event's dispatch. Composite input
handlers forward their child's context; wheel and pinch claim handlers keep
their query signature and open the viewer's lifecycle-acquired `WriterSource`
only for the interaction notifications. `PopScope` preserves synchronous
navigation outcome delivery and the existing observer ordering.

A widget that separates its render node from mutable callback captures registers its owner-local state (a
`DropTarget`'s receiver, a `Semantics` node's action table, each with its
`WriterSource`) in the interaction lane and stores only the lane's
`LocalPayloadTarget` ticket; the drag session and the semantics action handler resolve it
inside the UI runtime (ADR-0086 §3, ADR-0323 §1). The receiver is described under "`DropTarget`
registers one `DropReceiver` for its whole life", the action table under "`Semantics`
action handlers are owner-local `EventContext` callbacks behind one lane ticket
handler per node".

Animation listeners accept owner-local captures. Each `AnimatedSize` completed
status admits one event directly to the owner post-frame lane, before later
owner events. Build has no completion counter or delivery responsibility.
Delivery resolves the current `on_end` and opens its writable event context;
unmount cancels delivery. A callback failure leaves the lane's accepted tail
for the next frame rather than an internal completion loop dropping it.
`size_completion_keeps_owner_event_order_and_lifetime` checks ordering,
callback replacement and late installation, unmount, failure recovery and
painted endpoints; `animated_size_completion_writes_a_signal_after_build`
pins writable delivery after the frame.

`Dismissible` and `PageView` queue their events on the same lane ("Gesture release
retains the painted position" and "`PageView` reports page changes after the frame, in
order"). Animation-listener notifications are never delivered synchronously to user code:
user effects must not execute during a FLUI build. Deferred events use the latest
configured callback and are cancelled when their widget is disposed. A missing or closed
post-frame lane reports a warning and drops the event, never dispatches inline.

`GestureDetector`'s assistive activation runs inside the platform request's
own `EventContext`, the owner-local dispatch `Semantics` hands its handlers
(see the `Semantics` action handlers section), exactly as a key's activation does: the handler reads
the current callback from the live slots, releases the slot borrow and calls
it, and a disposed detector runs nothing. There is no queue, no rebuild and
no post-frame hop, so an Invoke on a `RawButton`, a `ControlSpec` control or a
`ContextMenuArea` row performs in the same dispatch as Enter
(`raw_button_press_is_reachable_through_a_platform_click`). Each request runs
its handler once and no frame replays it
(`repeated_assistive_taps_run_once_each_in_their_dispatch`,
`repeated_assistive_long_presses_run_once_each_in_their_dispatch`), and a
panicking handler reaches its dispatcher without costing the next request
(`a_panicking_assistive_action_leaves_the_next_one_deliverable`).

`Draggable`'s drag sessions open each callback's write through the widget's
`WriterSource`; its configuration cell is owner-local and never borrowed across
user code. An unmount mid-drag cancels from `dispose`, which runs in
`finalize_tree` outside any build, so the cancel callbacks' writes land; the
session's feedback entry is removed before its end runs user code
(`unmounting_the_source_mid_drag_cancels_it`).

The unmounted `LocalHistoryEntry::on_remove` navigation primitive takes no
`EventContext`: it needs an explicit navigation write-context contract rather than an
invented ambient writer.

Tests: `tests/drag_and_drop.rs`, `tests/page_view_events.rs`, and the
`event_context_tests` module of `tests/shortcuts.rs`.

## Layout and paint

### `Container` is one render object, not a conditional widget stack

**Rule:** a convenience widget's implementation shape must
not make the caller's unkeyed child state depend on which cosmetic options are
set.

**Problem:** a `Container` built as a conditional stack of `Align` / `Padding` /
`ColoredBox` / `DecoratedBox` / `ConstrainedBox` / margin `Padding` / `Transform`,
one level per set field, inserts or removes a level between the parent and the
child whenever a field is toggled, so reconciliation diverges there and an
unkeyed stateful child below is rebuilt from scratch. Alternatives (keyed
reparenting, a "compressed element" holding the intermediate widgets, a local
deactivated-element map) each duplicate an existing mechanism or add a new one.

**Choice:** render-level composition. `Container` is a `RenderView`
over one `RenderContainer` (`flui-objects`) that carries margin, additional
constraints, padding, alignment, color, decoration and transform as *fields*.
The child's slot is therefore structurally fixed and no option can move it.

**What it costs.** One alternative keeps composition in the render layer, with a
composed box building a real render-object subtree
(`RenderPadding` → `RenderDecoratedBox` → …) behind one widget/element. FLUI's
is a single render object that *re-derives* that subtree's geometry, paint,
hit-test and intrinsics as its own code. The upside is one node and no
composition machinery to build. The cost is that every contract the levels
would have inherited has to be re-proved here, and that is where this object's
defects have actually come from: an absent level and a zero-inset level are
not the same thing for hit-testing (which is why `padding` is `Option` and the
child is asked under a condition; see **Hit-testing** below). A composed
shape would make those classes unrepresentable rather than tested-for. It is a
legitimate future reshape, not a defect in this one.
Render-level composition fixes `Container` and not the general class, so any
other conditional-layer widget in this catalog keeps the same hazard.

Three properties follow:

* **State survives every toggle** with no `GlobalKey`, no retake, and no
  lifecycle churn — nothing for the caller to opt into, and no reparenting
  semantics leaking into an unmoved subtree.
* **The element tree is where the win is, not the render tree.** A conditional
  stack inflates and deflates an *element* per toggled option, and elements are
  not free: an upstream report on the equivalent widget-stack `Container`
  measures element inflation/deflation as a bottleneck during fast
  scrolling — "a thousand cuts problem" — and names constraining `Container` to
  a single element as a direct improvement. That is the load-bearing argument
  for this shape. The render-node accounting below is a cost statement, not
  the justification; read it as "what this costs", not "why we did it". FLUI has
  no equivalent measurement of its own yet, so this rests on an upstream
  maintainer's profiling, not ours.
* **Node count depends on whether there is a child.** With a child, identity
  (no options at all) in a widget stack passes the child straight through —
  zero extra nodes — so the stack is cheaper there. At exactly one option,
  the stack is also exactly one extra node (a single `padding` builds
  one `RenderPadding`), so node count ties. `RenderContainer` only wins on
  count from two options up, where the stack would otherwise add one level
  per option (up to seven if every option is set). **Childless, the stack is
  never free**: it reaches for a two-node placeholder (`LimitedBox` +
  `ConstrainedBox`) even with no option set at all (`Container()`), so
  `RenderContainer` already wins there. The only childless tie is a *tight*
  effective constraint — both `width` and `height` set, or an explicit tight
  `constraints` — which suppresses the placeholder and leaves the stack a
  single `ConstrainedBox` against one node here; a lone `width` does not
  qualify, since `BoxConstraints::is_tight` requires both axes, so that case
  still takes the placeholder and costs three. Every
  other childless option (color, padding, decoration, an alignment paired
  with a fixed size) only grows the stack's node count further, never brings
  it back below one. **What node count never buys, in either regime, is
  node weight**: `RenderContainer` carries every field — alignment, padding,
  margin, color, decoration, additional constraints, transform, plus the
  place of the child and the area it is aligned in, whether or not that option is
  set, so it is heavier than whichever single-purpose object the stack
  would have used, in every configuration including identity. The reason
  for this shape is the stable slot, not a cheaper or lighter
  `Container`.

**Intrinsics:** the one body of the container (ADR-0521 §2) answers a question about the content
too. A tight additional width or height turns the asked axis into a number (`Room::within`), so the
child is asked for a dry layout at that width and never for an intrinsic along it, and a
`LayoutBuilder`, or any child that refuses such a question, stands for an empty one.
`a_container_of_one_width_answers_over_a_child_that_does_not` holds it.

**Parent-data transparency:** a widget-stack identity `Container` (every option
absent) would build to the child itself, so `Row → Container → Expanded` and
`Stack → Container → Positioned` attach the parent-data widget directly to
Flex/Stack. A `RenderView` always inserts `RenderContainer`
(`ParentData = BoxParentData`) between them, so those trees panic at
`apply_ancestor_parent_data`. That is a named consequence of the stable-slot
choice, not an accidental drop: restoring identity passthrough would rebuild
the unkeyed child's state the moment any option is toggled on. The supported
shape is `Row → Expanded → Container` / `Stack → Positioned → Container`.
No test pins the panic.

Parent data is not the only consequence of that always-a-node choice.
Hit-testing has the same shape one level up: `RenderContainer` always bounds
the incoming position against its own box before doing anything else, while
an identity widget-stack `Container` is not a node at all and so bounds nothing. A
child whose own `hit_test` deliberately does not bound itself — `RenderTransform`
is the documented case — is therefore reachable outside the container's box in
that stack and not here, whenever *no* margin and *none* of the five gated
properties are set. Measured under a shared `RenderPadding` parent with a
scaled child, three of four probe points outside the box hit in the stack's tree
and miss here. Unlike the margin-band gate below, this one is **not** closed:
the gated-level reasoning that fixes that case does not extend to the outer
gate, because at identity there is no level to reason about — the node itself
is the difference.

**Collapsed branch:** the stack's three childless shapes — the placeholder
`LimitedBox(0, 0, child: ConstrainedBox(expand))`, an empty `Align`, and no
inner widget at all — all resolve to the same box, so `RenderContainer` has no
childless branch. `harness_container_childless_fills_bounded_and_collapses_unbounded`
pins the box it resolves to against hand-computed sizes (a bounded axis fills,
an unbounded one collapses, each axis independently). No test pins that the three
shapes agree with each other and with `RenderContainer`.

**Not carried over:** `foregroundDecoration`, `clipBehavior`, `isAntiAlias` and
`transformAlignment` have no FLUI `Container` setter. These are four
different kinds of gap, not one undifferentiated "not yet":

- **`clipBehavior` does not fit this shape at all.** [`PaintEffects`] gives a
  node exactly one clip slot, wrapping everything the node's `paint` records
  as one fragment. A stacked `ClipPath` (the `clipBehavior != Clip.none`
  branch) sits between `ColoredBox` and `DecoratedBox`:
  it clips the padding, color and child, and explicitly does **not** clip
  the decoration (`DecoratedBox` wraps the already-clipped `current`
  afterward, unclipped). The `paint` hook of `RenderContainer` records decoration, color
  and child as one fragment, so a `PaintEffects.clip` here would clip the
  decoration too — wrong. Adding this needs a paint-level re-split (a second
  recorded fragment, or a clip scoped to a sub-range of one), not a new
  `Option` field.
- **`foregroundDecoration` is additive.** A second decoration field, a
  `BoxDecoration::paint` call after the child (painted on top rather than
  behind), and a hit arm —
  `DecoratedBox`'s own doc states a foreground decoration participates in
  `hitTestSelf` exactly like the background one does.
- **`transformAlignment` is additive.** It needs an
  `alignment: Option<Alignment>` field folded into the pivot the way
  `RenderTransform` already combines one with its own
  base matrix, in the `transform` hook, which gives picture, hits and coordinates one matrix and
  knows the size.
- **`isAntiAlias` is additive and narrow.** In the stack it is a
  `ColoredBox`-only flag; nothing else in the stack reads it. FLUI's own color fill
  (`ctx.canvas().draw_rect(rect, &Paint::fill(color))`) always anti-aliases
  (`Paint::fill`'s default), with `Paint::with_anti_alias` already available
  to turn it off — adding the setter is one field plus one call-site change,
  not a structural gap.

What of a `BoxDecoration` border lies inside the box is folded into the padding
(`_paddingIncludingDecoration`): `RenderContainer` resolves the border at the ratio its
`Cx::device_pixel_ratio` answers (`Border::resolve`, ADR-0425 §5) and adds `ResolvedBorder::insets` to its
padding in its one body, for a layout and a question alike, so the child meets the inner
edge of the band its paint draws at the same ratio, and a change of ratio lays it out again. A
container whose decoration has no border reads no ratio
(`harness_container_insets_its_child_by_its_resolved_border`,
`harness_a_ratio_change_lays_out_the_nodes_that_read_it`). `color`
and `decoration` are not mutually exclusive: FLUI accepts both and paints color
over the decoration, the order the widget stack would have produced
(`DecoratedBox` enclosing `ColoredBox`), rather than panicking.

**Tests:** the geometry the collapsed stack owes is pinned against
the stack itself by `harness_container_matches_the_widget_stack_it_collapses`
(size, child size, absolute child position and hit path, over eight
configurations spanning both wet layout and hit-testing, each making a
different level decide). Chrome self-hit uses the same half-open gate as the
stacked `DecoratedBox`: the same differential probes the exclusive max edges of
the chrome. No test pins the decorated box's own paint rect inside the margin
(the level a stacked `DecoratedBox` exposes and a single node does not expose
as a separate render object), the state stability of an unkeyed child as each
optional property toggles (on `Container` and `AnimatedContainer`), or baselines adding the
child's offset.

**Hit-testing gates the child behind the SAME boxes the stack does — only
when a level exists to gate on, and none always does.** `RenderContainer`
is hit behind its child, before the decoration and the color (a child hittable
in a cut-out the decoration's rounded corners exclude must stay reachable),
but ordering is not the only thing that has to match the stack: the stack
inserts `Padding`/`ColoredBox`/`DecoratedBox`/`ConstrainedBox`/`Align`
between `Padding(margin)` and the child only when `padding`/`color`/
`decoration`/`additional_constraints`/`alignment` (respectively) is set —
`_paddingIncludingDecoration` is null, and so no `Padding` level exists,
precisely when `padding` is unset (FLUI's `BoxDecoration` never contributes
a padding of its own, so a decoration alone can't supply one either). With
NONE of those five set, the composed shape is `Padding(margin) → child`
with nothing between them, and nothing gates a hit-test there either — a
`RenderContainer` that always asked its child inside the decorated area alone would
reject a tap the real stack accepts. `padding` is therefore `Option
<EdgeInsets>` on `RenderContainer`, not a plain `EdgeInsets` defaulting to
zero: `None` (unset) and `Some(EdgeInsets::ZERO)` (explicitly zero) are
geometrically identical but hit-test differently, since an explicit zero
inset still gets a real (zero-inset) level.

Once at least one of those five IS set, every level that exists reports the
same box, the decorated area inside the margin, and rejects a position outside it
(`is_within_own_size`) before ever reaching the child, and when an alignment
is set specifically, the stack additionally inserts an `Align` level gating
on the narrower CONTENT box (inside the margin AND the padding) — a gate
whose OWN condition needs nothing else, since an `Align` level exists
whenever alignment does, independent of whichever of the other four are
also set. A collapsed node that let a child overflow past either gate, once
its condition holds, would expose a child whose own `hit_test` does not
bound itself to its laid-out box — `RenderTransform` deliberately does not,
so a scaled child stays hittable across its whole visually-overflowing
area — to a tap the real stack rejects.

Pinned in both directions by two cases of
`harness_container_matches_the_widget_stack_it_collapses`: a non-zero margin
with nothing else set (the overflowing child's tap in the margin band DOES hit)
against the same margin with a real padding level added (the identical tap does
NOT). `padding` is `Option<EdgeInsets>` on `ContainerStackCase` for the same
reason it is on `RenderContainer` — a composed tree that always inserted a
zero-inset `Padding` level would silently endorse the difference instead of
detecting it. The hook `hit_child` states both gates, and the content box is the area the body
aligned the child in (`Laid::place_in`, read by `Shown::child_area`).
`harness_container_hits_its_child_across_its_inset_box` pins that one: padding with an alignment does
not expose an overflowing child.

### `ParentDataView` ancestry is checked at attach, with catalog diagnostic labels

**Rule:** framework-user composition errors must not surface as internal
render-protocol panics.

**Choice:** misuse (e.g. `Expanded` under `Stack`) is rejected early with a
diagnostic naming the widget, its typical ancestor and the ownership chain, and
debug and release agree on the contract. It is expressed in Rust
as:

- `ParentDataView::{debug_type_name, typical_ancestor_description}` — catalog
  widgets (`Expanded`/`Flexible`/`Positioned`/`DirectionalPositioned`/`TableCell`/
  `GridCell`/`LayoutId`/`SliverCrossAxisItem`) override with short labels and ancestor
  families;
- `RenderObject::child_parent_data_type_id` — the render parent declares the
  `ParentData` `TypeId` it expects on children;
- `ElementTree::apply_ancestor_parent_data` validates provider `TypeId` against
  that expectation **before** `apply_parent_data_config` / `update_parent_data`
  touch the child's parent data, and panics with the same semantic message in
  debug and release.

**Why not wait for layout.** A mismatch left to
`LayoutContext::from_erased`'s `debug_assert!` would differ between debug
and release builds, hide the offending widget behind `TypeId` text, and let
secondary bootstrap `InvalidGeometry` panics mask the primary failure in
harnesses.

**Tests:** `expanded_under_stack_panics_at_attach_with_ancestry_diagnostic`
(`tests/parent_data_ancestry.rs`) asserts the attach-seam diagnostic and that the
message is not `LayoutContext::from_erased`. Happy paths are in
`tests/flex_parent_data.rs` and `tests/stack_positioned.rs`.

### Flow presentation and accessibility

Flow shares its owner-local delegate through `Rc`. Repaint notifications refresh
the presented child subset and accessibility geometry without rebuilding child
views. Replacing the delegate migrates its actual repaint subscription.
`flow_repaint_and_delegate_replacement_update_accessible_children` observes both
paths through the mounted widget and adapter-facing tree (ADR-0224).

### Custom painter accessible regions

`CustomPaint` reports paint and semantics impact independently when replacing
delegates. Its committed layout size supplies `CustomPainter::semantics_regions`
even when the new delegate declines a configuration-driven semantics rebuild.
`custom_painter_regions_follow_semantics_only_updates_and_layout_size` observes
label-only replacement and resized region bounds through the adapter-facing
accessibility tree, retaining the host/key identity (ADR-0223).

### An observer is a watch on a leader it places

**Choice:** `GeometryObserver` and `VisibilityObserver` (`observe/`) each wrap their child in
a leader of their own (`RenderLeaderLayer` under a `LayerLink` minted with the state) and take
a `LeaderWatch` on that link in `create_state`. The state owns the watch and the
listener's `Subscription` in one `Option`, `None` without a pipeline or a post-frame
lane, and is dropped with the state; the listener holds a `Weak` to the record that keeps the
latest callback (and, for the visibility observer, its thresholds and margin), and runs it
through `commit`. The watch reports in logical pixels. `GeometryObserver` reports its size and
corner; `VisibilityObserver` maps the child's box through the watch's transform, takes the
rectangle that covers it, and reports the part of it inside the watch's clip grown by the
margin, over its area, only when that fraction moves across a threshold
(`a_visibility_observer_reports_only_when_a_threshold_is_crossed`). The clip is the paint clip,
so a pinned header over the child does not lower the fraction
(`a_visibility_observer_under_a_pinned_header_counts_what_the_header_paints_over`).

**Why:** the pipeline owner already reads the watches whose leader an applied scene may have moved
and queues one post-frame delivery for a leader that did, so the observer asks for
no frame and runs no comparison of its own. A loop of post-frame callbacks
that each observer re-registers and that reads the presented placement would cost each observer
a registration and a read on every frame, where the pass reads the leaders under what the frame
changed, and for the others compares at most the effects of the content that holds them
(`flui-rendering`'s `leader_watch::a_frame_reads_the_leaders_it_moved_and_no_other`), and the
registration would have to be kept and dropped with the state. The pass holds when a delivery is
queued, the re-queue after a listener's panic and the pruning of dead watches; each observer
holds its latest callback and what it last reported (next section).
**Test:** `a_geometry_observer_reports_a_size_change_once`,
`an_observer_whose_subtree_does_not_move_runs_nothing_in_a_frame`.

### An observer keeps what it last reported

**Choice:** the record a report reads (`Observation`) keeps the `ObservedGeometry` its last
report carried, in logical pixels, `None` before the first and after a report that found the
leader out of the scene. A delivery reads the watch when it runs, converts it with the
pipeline's scale at that moment and reports nothing when the logical value equals the kept
one, so the delivery a change of scale factor queues for a stationary child runs no
callback; the kept value is set before the callback runs, so a change the callback
panicked on is not delivered again. An offstage round trip that a deferred delivery
spans is coalesced by the watch and not reported (`docs/gaps.md`, "A leader watch
coalesces an offstage round trip that a deferred delivery spans").

**Why:** the watch compares each applied scene with the one before it, not with what a
listener heard. A delivery that a panic in the post-frame lane puts off to the next frame
runs after that frame's comparison, which may have moved the leader back: it would report
the geometry the callback already had, and the change that queued it is gone. Carrying
the geometry with the queued delivery would report that stale value instead, and the
frame that moved the leader back queues nothing more while a delivery waits, so the
callback would end on the wrong geometry; it would also change the watch in
`flui-rendering`, which compares with the previous scene and not with what a listener
heard. The watch's comparison stays the one source of when a delivery is
queued; the kept value decides only whether a queued delivery still carries news.
**Test:** `a_deferred_report_of_a_child_moved_back_runs_nothing`.

`VisibilityObserver`'s `Observation` keeps the fraction its last report carried, `None` before
the first, not the geometry: a report is due when the fraction now lies on another side of the
current thresholds than the kept one, so a rebuild that changes the thresholds compares the two
under the new ones. The watch hears only a change of the leader, so a rebuild that changes the
thresholds or the margin of a child that stays put queues a read of its own in the post-frame
lane, one however many rebuilds ask before it runs, and never calls the callback during the
build. Before the leader is first painted, a read reports nothing.
**Test:** `a_rebuilt_margin_is_read_for_a_box_that_stays`,
`a_rebuilt_observer_reports_its_latest_thresholds_to_its_latest_callback`,
`a_visibility_observer_that_panicked_reports_its_next_crossing`.

## Controls

### An anchor in a text is a claim, not a link

**Choice:** a `TextAnchor` holds a `flui_objects::LinkClaims`. A text that is given the anchor makes
a claim with a `LayerLink` of its own in `create_state` or `did_update_view`, keeps it beside its
other state (`AnchorClaims`) and drops it in `dispose` or when a rebuild takes the anchor away; the
newest claim is the one followed. `TextFollower` configures `RenderFollowerLayer::of_claims`, whose
field is `Watched`: a claim made while the tree is built marks the mounted follower for paint, and
its layer takes the link of the frame that is painted. `TextAnchorObserver` hears of a claim in the
same place and does no more than queue one read in the post-frame lane, where it moves its watch to
the link followed by then; it keeps what it last told, as the two observers above do. The callback
runs in `PostFrameHandle::asking_for` with the line that made the anchor, which the report of a
window that never settles then names.

**Why:** a link shared by two texts, as the sides of a cross-fade are, would be published twice in
one scene, and the one that goes last would leave the link with nothing. A claim that told its
observer at once would run it in the middle of a build, against a scene that does not hold the new
text yet, and report a `None` between two places.
**Test:** `an_anchor_in_two_texts_is_the_newer_ones`,
`a_replaced_text_leaves_its_anchor_no_frame_without_a_place`,
`a_callback_that_never_settles_is_reported_with_its_anchor`.

### The limits of a text are a scope of their own, apart from its style

**Choice:** `DefaultTextLimits` provides the line limit and the overflow of the `Text`s below, and
`DefaultTextStyle` the style and the alignment. A scope of limits replaces the one above it whole:
`new` takes both, and `merge` reads those above and changes one.
`DefaultTextBreaks` is a third, for the hyphens and the word break (ADR-0631): they follow the languages of an
application and are said once around it, while limits are set for one toolbar.

**Why:** Flutter's `DefaultTextStyle` holds all four
(`flutter/flutter@3.50.1 packages/flutter/lib/src/widgets/text.dart:63-73`), and each component that
styles its texts inserts one, so a limit set for a toolbar or a table ends at the first card, row or
button in it. A style that read the scope above for what it leaves unset would cost each
`DefaultTextStyle` a second element, or each `Text` a dependency on every style above it. The text
pays one more lookup instead, and a subtree that sets limits one element.
**Test:** `a_text_takes_the_limits_around_it`, `merged_limits_change_what_they_name`,
flui-material's `limits_reach_the_texts_of_components`.

### A text says that it is cut after the frame, to a handle that counts

**Choice:** `RenderParagraph::is_cut` answers from the committed layout with the judgement
`content_fit` makes, and a `TextCutListener` hears a change of it inside layout. `TextCut` holds how
many of the texts given it are cut and queues one write of a signal in the post-frame lane. A text's
claim is dropped in `dispose` or when a rebuild takes the handle away, which takes the text out of the
count. It asks the window that reads the answer for a frame, since the text may stand in another.

**Why:** a callback with the layout, as Compose's `onTextLayout`, runs in the middle of the frame,
where nothing may be written; and a flag each text wrote would hold what the last one said, so a cut
text that replaces another would show the button gone for a frame. Reading the answer is reading a
signal, so only what reads it is built again.
**Test:** `what_is_built_from_a_cut_text_stands_while_it_is_cut`,
`a_handle_answers_for_the_texts_that_hold_it_now`,
`a_replaced_text_leaves_no_build_with_another_answer`, `a_text_in_another_window_reports_its_cut`.

### Controlled catalog inputs

`Slider` and `Disclosure` implement ADR-0124. Input proposes values through
`EventContext`; only parent configuration commits them. The slider paints and maps
pointers against allocated bounds, honors inherited or explicit direction, and
keeps extreme interpolation finite. Disclosure unmounts its collapsed body and
keeps a real focusable header. Both recheck mounted writer and focus authority
after reentry, and guard independently owned callback and view retirement tails.
`controlled_slider_input_and_geometry` and
`controlled_disclosure_state_and_geometry` pin these decisions through
actual input, frame geometry, semantics and retirement producers.

Captured gesture groups share their owning state's mounted admission. Disposal
revokes admission before recognizer retirement, and delivery checks it between
recognizers so an earlier callback can unmount the group safely. A retained
Listener route still receives its terminal event; its disposed composite
recognizers are no longer invoked. The controlled slider retirement row pins
mid-contact disablement, stale Move/Up delivery and a fresh mounted contact.
Disclosure explicitly merges its named Focus/action header semantics while its
body remains a separate subtree; indicator direction uses the header allocation.

### Activity indicator paint isolation

ActivityIndicator owns a repaint boundary around its animated CustomPaint.
Its geometry and semantics stay unchanged while it moves. The raster side draws
the arc at each tick and no content changes (ADR-0606). Where the tree paints it,
under a clock slowed or paused, a tick changes the content version of its own
boundary alone: `indicator_ticks_preserve_surrounding_paint_content` observes a
moving arc beside an unchanged surrounding. The keyed permission-migration
cases also exercise nested isolation across pause, relocation and resumption.

## Images

### Every keyed image loads through its UI runtime's cache

Each UI runtime keeps one `flui_assets::ImageCache`, which `Image` acquires in
`create_state` as `ImageCacheCapability` beside its lanes and HTTP client and
hands its provider in `ImageServices` (ADR-0387). The cache keeps the decoded
images within a byte budget and the loads in flight (ADR-0250; `flui-assets`'
`ARCHITECTURE.md`): it coalesces loads and cancels one when its last waiter is
dropped, so every `AssetImage`, `NetworkImage`, `MemoryImage` and `FileImage` of
one source in one runtime shares the one decode the cache keeps for every request
it covers. A request it does not cover (a larger box, or `full_resolution()`)
starts an upgrade, a decode at the larger size that replaces the entry, and
requests made meanwhile join it. Another runtime keeps its own, and the
runtime trims its cache under memory pressure. Eviction cannot invalidate a pixel
handle held by an already displayed image. `Image` probes `ImageProvider::cached`
before it starts a load, so an image the provider already holds renders in the
same frame. On a host without the capability an asset or network load answers
`ImageProviderError::ImageCacheUnavailable` and reads nothing, while a memory or
file image decodes through a cache of its own with a budget of zero, so it still
shows. An `AssetImage` reads through the asset bundle `Image` acquires as
`AssetBundleCapability` (ADR-0384 §6). Their `ImageCacheKey` holds the asset key,
the URL, the encoded bytes or the path alone: the cache, the bundle and the client
an `Image` acquired do not change while it is mounted, so the key need not name
them. A `MemoryImage` keys by its bytes' content (a hash, then the bytes on a tie),
so two copies of one buffer share a decode; a `FileImage` keys by its path, so an
image rewritten on disk shows as first decoded until the cache drops it. Two HTTP
clients can be answered different images at one URL, so the cache keeps a network
image under its client's `HttpAuthority` as well (ADR-0280 §6), and
`NetworkImage::cached` probes with the client its `Image` acquired. A custom
provider keys by a typed value (`ImageCacheKey::custom`), never equal to a
built-in key or to a value of another type.

**Tests:** `asset_images_share_their_runtimes_cache_until_memory_pressure`,
`memory_and_file_images_share_their_runtimes_cache`,
`memory_and_file_images_decode_without_a_cache`,
`network_images_scope_cached_and_pending_responses_to_their_cache`,
`an_image_missing_a_service_answers_which_one`,
`one_cache_keeps_two_clients_images_of_one_url_apart` (`flui-assets`), and
`asset_image_async_reuses_completed_decodes_after_cold_failure_recovery`, which
removes the actual source after decoding and repeats async resolution, including
cold failure followed by recovery.

### An image decodes at the size its layout can show

`Image` hands its `RenderImage` a `DisplayDemand` its state owns (ADR-0422 §1). Layout writes the
folded constraints there, and their change registers the state's check with `PostFrameHandle`,
which asks for no frame. The check runs after the frame, and builds the `ImageRequest` from those
constraints, the device pixel ratio `MediaQuery::device_pixel_ratio_of` gave the last build (the
pipeline's without a `MediaQuery`, one for a ratio that is not finite and positive), and the
placement: the box `RenderImage::box_size` takes for the source, the rectangle the fit draws in
it, then `decode_step` per axis (§2, §3). `BoxFit::None`, a nine-slice and
`Image::full_resolution` ask for the whole source. So a keyed image starts its first load one
frame after its first layout, except that a source the cache already holds at any size shows at
once, and a resize that stays within a step starts no load. A first load stays in flight whatever
the layout asks meanwhile, within its step or past it, since its step is known only once its
answer gives the source's size, and that answer checks again: a box animated during the first
load starts one load, and one more after the answer if it grew past the step. An upgrade asks for
the per-axis maximum of the pixels shown and the step the layout needs, so an answer that keeps
what it asked for covers the pixels shown and shows; a `Fill` box that grows wider and shorter
asks for the width it needs and the height it holds. In a context with no post-frame queue no
check can run, and the whole source loads as the image mounts; where the queue refuses a check
(its UI runtime retired), the next build loads the whole source, since the refusal comes from a
layout's wake or a load's own task, where no provider code may run.

Each source change opens a generation (§5). An answer of an older one is dropped; an answer is
shown when nothing of its generation is shown yet, or when it covers what is shown on both axes
and exceeds it on one, so a late smaller answer never replaces a larger one, and a
`gapless_playback` source change keeps the old pixels until the new source's first answer. A
failed first load, or one whose provider panics, stops the generation's loads. A failed or
panicking upgrade, one answered short of its size, or one answered and not shown, keeps the
pixels and refuses the size it asked for, and no size a refused one covers is asked again until
the source changes or the widget mounts again. A generation keeps `REFUSED_KEPT` refused sizes
apart (`image::resolve`), none covering another, and past that folds them into their per-axis
maximum, so failures at sizes that do not cover each other are not asked again in turn. A panic
in `cached`, `decode_job`, `resolve_async` or its future is caught with
`flui_foundation::panic::catch`, recorded, and raised again. The future that ends is destroyed
under the same `FirstPanic` as its last poll: a destructor that panics after an answer fails the
load in its place, and one that panics after a panicking poll leaves the poll's panic the one
raised. A future that panics as a source change cancels it has its panic raised once the new
source has started. A panic in `cache_key` is not
contained and unwinds through `init_state` or `did_update_view`, where an update keeps the old
provider. A provider answers the request it is given: `resolve_async`, `cached` and `decode_job`
take the `ImageRequest` and answer a `DecodedImage`, whose `source_size` is what the render
object lays out by and a nine-slice's centre is measured in (§6, §8).

**Tests:** `a_large_memory_image_in_a_small_box_keeps_the_step_and_lays_out_as_its_source`,
`each_placement_asks_for_the_pixels_it_draws`, `each_layout_asks_for_the_pixels_it_draws`,
`growing_past_a_step_loads_once_and_keeps_the_old_pixels_until_the_answer`,
`a_fill_box_grown_wider_and_shorter_loads_once_and_shows_both_axes`,
`shrinking_loads_nothing`, `a_failed_upgrade_keeps_the_pixels_and_is_not_asked_again`,
`failures_at_sizes_that_do_not_cover_each_other_are_each_asked_once`,
`a_provider_that_panics_is_not_asked_again`,
`a_provider_whose_cached_panics_loads_nothing_of_that_source`,
`a_cancelled_load_that_panics_as_it_drops_still_starts_the_new_source`,
`a_first_load_in_flight_is_kept_while_its_box_changes`,
`an_answer_smaller_than_the_pixels_shown_does_not_replace_them`,
`a_gapless_source_change_shows_the_new_sources_first_answer`,
`a_device_pixel_ratio_change_asks_again`,
`a_device_pixel_ratio_that_is_not_finite_and_positive_reads_as_one`,
`an_image_under_intrinsic_height_loads_once_more_when_its_source_size_lands`,
`a_nine_slice_of_a_source_cached_reduced_draws_at_its_scaled_centre`,
`without_a_post_frame_queue_an_image_loads_its_whole_source_as_it_mounts` and
`a_refused_check_loads_the_whole_source_at_the_next_build_not_in_layout`; the rule of which
answer shows is held by
`an_answer_shows_only_when_it_covers_and_exceeds_what_its_generation_shows`,
`an_upgrade_answered_and_not_shown_refuses_its_size`,
`refused_sizes_keep_apart_until_the_bound_and_then_fold` and an answer of an
older generation by `a_late_answer_of_an_older_generation_is_dropped`, all in `image::resolve`,
and by `a_retired_providers_late_completion_cannot_replace_the_current_image`.

The state's loads wait for the cache's slots at the level of one `flui_assets::SharedPriority` it
keeps (ADR-0431 §2): `Prefetch` until the demand reads `painted`, then `Visible`, set in the check
before a load starts. The first paint wakes the check, so a row laid out in a list's cache extent
loads behind the rows shown and moves ahead once scrolled into view. A state without a post-frame
queue starts visible. An image moved back into the cache extent is not demoted ([gaps](../../docs/gaps.md)).

## Icons

### Animated icon data is constant key frames, checked once

`AnimatedIconData` is key frames: one time line, and per path an opacity and a point list per
command for every frame, with an optional cubic per gap. Constant data borrows `'static`
slices (`from_static`, no allocation, usable in a `const`), run-time data is checked by
`try_new` and shared behind an `Arc`; both are one type, so a pack's constants and an imported
icon draw the same way. The check refuses mismatched frame counts, unordered times, values
that are not finite, opacities outside `[0, 1]`, and a gap whose curve overshoots out of the
finite range. Interpolation weighs the two ends (`a·(1−t) + b·t`), never their difference, so
two finite extremes stay finite through the middle. `AnimatedIcon` takes the caller's
animation, clamps its progress and keeps the last finite one, so an icon never vanishes and
never publishes geometry that is not finite; mirroring under right-to-left text is the data's
flag, because only the icon's author knows whether it points somewhere. The pictures come in
as constants generated ahead of time from SVG key frames (`flui-material`'s
`tests/animated_icon_data.rs` writes its pairs), not through a runtime parser.

`animated_icon::icon_data_is_checked`, `animated_icon::the_frame_follows_the_progress` and
`animated_icon::theme_and_direction_shape_the_icon` pin the three.

### A symbol effect moves the painted box, never the layout or the label

`SymbolEffect` wraps an icon's built content in a crate-private host that owns one controller
and turns its progress into scale, turn and opacity tracks (`Keyframes` over a one-second
cycle, stretched to the effect's duration and `Speed`), so an effect is a transform and an
opacity on the icon's own box and layout never changes. What plays it is part of the type: a
one-shot effect needs `on_change(u64)` and a repeating one `active(bool)`, so a bounce with no
trigger does not compile. A one-shot or repeating effect ends at rest, which is where an
inactive repeating effect stops: it runs the cycle in progress to its end. Transitions play
when first applied, which keeps them declarative: an app toggles by switching `appear` and
`disappear`. A replace keeps the outgoing content under an `ExcludeSemantics` until the fade
ends, so assistive technology hears one label. A trim belongs to paths, so `PathEffect` is a
method of `AnimatedIcon` only and a glyph icon cannot be handed one. `IconThemeData` carries
an ambient effect for icons a container did not build itself, the way `NavigationBar` bounces
whatever icon view a destination holds.

`symbol_effect::each_effect_peaks_where_its_timing_says`,
`symbol_effect::a_replace_cross_fades_and_only_the_new_label_is_heard` and
`symbol_effect::reduced_motion_keeps_the_icon_still_or_at_its_end` pin the three.

## Motion

### Grouped animation ownership

Switcher transfers all current and outgoing controller seats in one Vsync update
before exposing migration to callbacks. `switching_entries_finish_migration_before_a_wake_failure`
observes the committed registrations inside a failing wake and verifies disposal
of the faulted lifecycle actor followed by a fresh working cross-fade.

Completed Switcher entries leave the outgoing collection before any cancellation
or authored destruction. Cached transition snapshots retain `Rc` ownership under
the collection borrow, then clone authored views after releasing it. Each entry
keeps independent curve, child and transition ownership in terminal slots, while
its driver always performs logical cancellation, including during incoming unwind.
Collection cleanup therefore withdraws the remaining drivers after a first
failure without invoking the opaque capture tail. Lifecycle disposal withdraws
both current and outgoing entries before retiring either collection.

`outgoing_switcher_retirement_preserves_independent_captures` exercises an actual
mounted cross-fade, outgoing-child destruction and a subsequent healthy switch.
The private `switcher_entry_retirement_preserves_logical_cleanup` matrix isolates
physical entry destruction: healthy, a first entry's child or transition failure,
an incoming unwind and the entry tail, each destroyed once. It also verifies every
registry seat and run future is cancelled, followed by healthy retirement.

Dismissible restores its shared collapse owner before publishing that same
batched migration. `collapse_owner_storage_is_committed_before_migration_callouts`
uses the private storage seam to check reentrant access, failure propagation and
completion through the retained owner. The mounted row
`a_collapsing_dismissible_survives_a_migration_wake_failure` separately verifies
the lifecycle fault boundary retires both owners and a fresh collapse completes.

### Independent implicit property motion

`AnimatedContainer` uses the same independent property ownership for alignment,
insets, Oklab color and both sizes. The color is a `TrackedMotion`, stated as a motion track where the
raster side can draw it, and staged in one `MotionUpdate` with the others, so a refused motion leaves all of them
as they were. Its decoration is a `SentMotion`, staged in the same update: a
`DecorationTrack`, or the tree's where the borders inset the child differently, since the child moves
with them (`a_container_moves_its_child_with_the_border_that_insets_it`). Its transform has separate normalized motion
and a concrete `TransformTween` using ADR-0149 decomposition. Changing color
does not restart size or transform. Matrix replacement guarantees C⁰ continuity;
numeric components retain C¹ motion. Absent endpoints snap. Non-finite initial
optional properties are omitted; non-finite live targets preserve the existing
numeric update as a whole. Plain `Lerp` keeps its own NaN contract.

`container_refused_colour_motion_preserves_the_admitted_goals` pins the shared update.
`container_retarget_preserves_the_laid_out_size_velocity` measures both axes
with layout quantization included in its tolerance. The painted alpha row
`container_color_retarget_preserves_painted_alpha_progress` reads display-list
paint within 8-bit color precision. `container_property_motion_settles_and_unmounts_independently`
observes curve and spring exact settlement after a color-only update and registry
withdrawal on unmount. `non_finite_container_targets_preserve_the_last_admitted_layout`
pins initial omission and delivery of previously admitted size goals after refusal.

`AnimatedAlign` owns alignment and optional factor motion independently. Each
property uses typed `AnimatedValue` components under the presentation's Vsync;
one weakly connected notification channel dirties its inner `AnimatedBuilder`.
Retargeting alignment does not restart a factor's run or extend its deadline.
Present factors preserve their physical velocities; appearing and disappearing
factors snap because there is no value to interpolate on the absent side.
Unset factors reach `Align` as unset, preserving constraints-fill semantics.
Negative factor overshoot clamps to zero at layout. Non-finite targets refuse
the whole numeric update before any property's motion is changed.

`align_retarget_preserves_the_laid_out_velocity` observes position differences
through actual layout. `align_changes_leave_an_unchanged_factor_on_its_original_deadline`
pins independent progress. `align_spring_settles_and_optional_factors_snap_independently`
covers exact spring settlement, absent factors and unmount withdrawal.
`invalid_align_targets_preserve_all_running_layout_properties` verifies rejected
numeric updates keep both old layout trajectories deliverable.

### Implicit widgets are named types over one motion builder

Each implicit widget is its own thin public struct (`AnimatedOpacity`,
`AnimatedScale`, `AnimatedPositioned`, …), not an instance of one generic
`Implicit<P>`: rustdoc and compiler errors name the widget the author wrote.
What they share is the `MotionBuilder` trait (`duration`, `curve`, `spring`,
`motion` over one `MotionSpec`), which the controls in `flui-material`
(`Switch`, `NavigationBar`, `DefaultTabController`) implement too, and the
lifecycle of a single animated value, `ImplicitMotion<T>`, which stays
`pub(crate)`: a public owner type would freeze the SDK surface for no caller
that needs it. `AnimatedAlign` and `AnimatedContainer` keep their per-property
motion and take only the builder.

`AnimatedSize` moves during layout, so its owner lives in the view state, not
the render object (ADR-0190): the state binds the `SizeMotion` to the
ambient `VsyncScope` in `did_change_dependencies`, and the render object holds
a non-owning `SizeMotionHandle`, by which its layout proposes a run and the end of the
frame's layout starts it (ADR-0521 §5). It moves on
a critically damped spring unless told otherwise.

`changing_only_the_duration_preserves_motion_and_sets_a_new_deadline` pins the
builder merge, `new_implicit_widgets_keep_velocity_across_a_spring_retarget`
the spring path of the motions that run as animations,
`animated_size_defaults_to_a_critically_damped_spring` the default and
`an_active_size_run_migrates_between_registries` the owner staying with the
state.

`AnimatedSlide`, `AnimatedScale`, `AnimatedRotation`, `AnimatedOpacity`, `AnimatedBlur`,
`AnimatedBackdropBlur`, `AnimatedClip` and, for its color, `AnimatedContainer` own a
`TrackedMotion` (`src/animated/tracked_motion.rs`). Under a spring, a cubic curve or a linear one it holds the
animation at the new target and states the whole run from the value shown, its velocity kept, as a
motion track (ADR-0439 §2): the raster side draws the track and the hit test reads it at the event's
time, so the tree builds and paints nothing while the child moves. It asks for that at each new
target: in a tree with no runtime, under a curve that is no single cubic, and where a run does not
move with the frame clock (`Vsync::runs_in_real_time`: a muted subtree, reduced or scaled motion, a
motion clock at another rate) the animation runs instead. Both follow the retarget rules above by one function
(`flui_animation::__runtime::Underway::turn`), the shortened reversal and the deadline a curve-only
change keeps included, and so does a run that passes from one to the other; an animation that takes
over from a track shows the value it starts from for one frame more, since an idle animation starts
with the next frame.
A child that fades out leaves semantics as the fade begins and the scene when it rests
(`motion_tracks::a_fade_to_nothing_draws_its_child_until_the_track_rests`).
`motion_tracks::a_curve_draws_the_same_as_a_track_and_as_an_animation` compares them refresh by
refresh, `motion_tracks::a_retarget_mid_flight_keeps_the_drawn_place_and_velocity` pins the spring
and `motion_tracks::a_run_that_does_not_move_with_the_clock_states_no_track` the choice.

`AnimatedMeshGradient` and the lens of `AnimatedBackdropBlur` own a `SentMotion`
(`src/animated/sent_motion.rs`), which states the motion by a `MeshTrack` or a `LensTrack`, whose runs add up: a new target adds the run
that fades the old one out, beside what is left of the runs under way, so each point or number keeps its place and
speed and arrives with the new run
(`mesh_gradient_box::an_animated_mesh_gradient_states_its_motion_once`,
`animated_lens::a_lens_states_its_motion_once`). Where the tree has to move the value, it goes from
the one shown to the new one, as `AnimatedLerp` does.
`AnimatedDecoratedBox` owns one too, over a `DecorationTrack`, which blends whole decorations by the same
`BoxDecoration::lerp` the tree uses
(`moving_decoration::an_animated_decorated_box_states_its_motion_once`).

### Implicit retarget captures the displayed sample before changing easing

When a target changes, implicit animations read their current value or eased
progress before configuring the new curve. The replacement tween starts at that
sample. Container and alignment properties share an optional restart progress,
so unchanged properties are re-anchored at the same instant as changed ones.
A curve-only update keeps the existing run timeline.

The public rows `opacity_retarget_with_a_new_curve_keeps_the_displayed_sample`,
`padding_retarget_with_a_new_curve_keeps_the_displayed_sample`,
`container_retarget_with_a_new_curve_keeps_the_displayed_sample`,
`align_retarget_with_a_new_curve_keeps_the_displayed_sample` and
`rotation_retarget_with_a_new_curve_keeps_the_displayed_sample` pin continuity
through rendered opacity, layout and a transform layer. The container row also
keeps an unchanged height continuous. The separate row
`changing_only_the_curve_keeps_the_existing_deadline` pins the original completion
deadline. It does not prove position or velocity continuity for curve-only
changes. Container and alignment still use the shared progress path described above.

Opacity, padding and rotation own `AnimatedValue` motion rather than reconstructing
a tween over normalized progress. Target and curve changes are admitted together;
each component inherits its last published velocity. Opacity keeps the same
render proxy; padding's builder keeps a stable observed stream and reads its
component sample for layout. Rotation's stable proxy observes angular motion in
turns. All three expose curve and spring configuration, and
retain the owning registration until state disposal. Non-finite initial values
use transparent opacity or zero insets; invalid later targets retain the admitted
run. Padding clamps sampled insets to non-negative values at the layout boundary.
`opacity_retarget_preserves_the_painted_velocity` and
`padding_retarget_preserves_the_laid_out_velocity` compare the actual producer's
position intervals on either side of interruption;
`rotation_retarget_preserves_the_painted_velocity` does the same through the
transform layer. Changing to the shorter rotation path retains the incoming
velocity, brakes and settles at the nearest equivalent; the public
`animated_rotation_retargets_on_a_path_change` row pins that behavior.

### One effect primitive, two compositions

`Effect` (fade, slide, scale, rotate, shimmer) is the one primitive, composed
two ways. A `Transition` is reversible: an entry and an exit slot per effect
kind, so appearing and disappearing play the same effects backwards;
`a + b` keeps `b`'s effect in every slot both fill, and `asymmetric` takes the
two sides from different transitions. `Effects` is a timeline: entries run in
sequence (`then`) or together, each over its own span, which a reversible
value cannot express. One algebra for both would lose either reversal or
sequencing. `AnimatedSwitcher`, the animated lists and `Animate::transition`
play a `Transition`; `Animate` with a trigger plays `Effects`.

`transition_merge_keeps_the_right_operand_per_slot` pins the merge;
`motion::on_mount_plays_the_timeline_in_order` pins the timeline.

### Effect progress is linear in time and a transition's side latches at rest

`Animate` drives its progress with an `AnimationController`, not an
`AnimatedValue`: a value owner starts and arrives at rest, so a timeline read
through it would bend every entry's timing, while a controller's `animate_to`
runs linearly and scales a partial run by the distance it covers. Each
`Effects` entry eases its own span; a `Transition` reads progress through its
curve. Interrupting a run reverses from the displayed progress, and the side of
a `Transition` (entry or exit effects) is chosen only when a run leaves rest,
so an interrupted exit plays its own effects back instead of switching to the
entry's. Effects compose in a fixed order, rotation inside scale inside
translation, and a scale about a non-centre alignment is a centre scale plus a
translation, so no new render object is needed.

`motion::on_mount_plays_the_timeline_in_order`,
`motion::target_reverses_mid_flight_without_a_jump` and
`motion::a_scale_effect_keeps_its_alignment_fixed` pin the three.

### A shimmer publishes its sweep; each skeleton paints its share

`Shimmer` owns one sweep, a `RepeatingMotion`, and publishes it to the subtree: a track the raster side
moves the band by with no frame of the tree, or a phase to repaint by where the motion clock is not at
its own rate (ADR-0439 §2). A shimmer that stands still has neither, and its skeletons are flat; a `Skeleton`
paints its own slice of the one band, offset by its position under the
shimmer's paint anchor, so every placeholder in a shimmer shares a band
without an offscreen group. The shimmer effect over arbitrary content is a
`ShaderMask` layer instead, which the engine already applies. The render-side choice is recorded in
`flui-objects`' `ARCHITECTURE.md` ("Skeletons paint their own share of one
shimmer band"). `skeletons_share_one_band`, `a_shimmer_sweeps_with_no_frame_of_the_tree`,
`a_shimmer_keeps_its_place_as_the_clock_changes_pace` and
`a_shimmer_effect_masks_the_child_mid_sweep` pin them.

### Particles step on the frame clock and stop when idle

`ParticleEmitter` runs its system on an unbounded `AnimationController` whose simulation reads
elapsed seconds, so time comes only from the frame scheduler and the virtual clock drives
tests. Each tick integrates in fixed steps of 1/60 s, at most fifteen a tick: a pause of the
ticker up to a quarter second is caught up exactly, a longer one removes the live particles,
and the rate never makes up a pause. The simulation's `is_done` reads an idle flag the clock's
listener sets once nothing is alive and the rate has finished, so the clock ends its own run
rather than being stopped from inside its listener; a burst starts a new run. Every quantity
that reaches the atlas is checked when a particle is placed, and a particle whose sprite is not
finite, leaves the engine's `f32` range or lies farther than its size outside the box is
removed in that step. A `ParticleController` holds a weak link to at most one mounted emitter:
a second emitter built with it runs without it until the first unmounts. The particles cases
of `animation_and_visibility` pin each rule (`a_paused_ticker_catches_up_in_fixed_steps`,
`non_finite_particles_never_reach_the_atlas`, `a_controller_drives_one_emitter`,
`presets_never_flash`, …).

### The catalog's motion components under reduced motion

Under `MotionOverride::Reduce` an ordinary finite run finishes on the next tick (ADR-0195,
ADR-0218); decorative motion is never kept alive through `Preserve`, and physical scrolling and
momentum stay on `Preserve` as ADR-0195 requires. One row per component, each held by the test it
names:

| Component | Under reduced motion | Test |
|---|---|---|
| `AnimatedIcon` | the frame at the target progress, no morph | `animated_icon::reduced_motion_shows_the_target_frame` |
| `SymbolEffect` | discrete and repeating effects keep the icon still; `replace`, `appear`, `disappear`, `draw_on` and `draw_off` show their end on the next frame | `symbol_effect::reduced_motion_keeps_the_icon_still_or_at_its_end` |
| `ReorderableList`, `ReorderableGrid` | `reorderable::reduced_motion_moves_the_rows_at_once` |
| `Carousel` | autoplay off; `animate_to_item` jumps; the snap after a user's fling is physical scrolling and unchanged | `carousel::reduced_motion_stops_autoplay_and_moves_at_once` |
| `PageIndicator` | the dots follow the page without a transition | `page_indicator::reduced_motion_turns_the_page_at_once` |
| `ParticleEmitter` | emits nothing; live particles are gone on the next frame | `particles::reduced_motion_emits_nothing` |
| Wavy progress indicators (`flui-material`) | amplitude 0, the flat Expressive style | `progress_variants::waves_rise_lie_flat_and_travel` |
| Indeterminate progress indicators (`flui-material`) | a still, visible frame (ADR-0192) | `progress_indicator::reduced_motion_keeps_visible_loading_without_continuation` |
| `LoadingIndicator` (`flui-material`) | one still shape | `progress_variants::loading_indicator_stands_still` |
| Determinate progress (`flui-material`) | the value jumps, no tween | `progress_indicator::reduced_motion_determinate_switches_keep_their_meaning` |

### Selected pointer coordinates retain the admitted motion sample

A selected hit path carries its global-to-local mapping through delivery.
Changing the animation after selection does not remap that pointer event;
the next selection observes the new committed sample.
`a_moving_slide_preserves_selected_pointer_coordinates` drives an owner-bound
slide, changes its public sample between selection and delivery, and observes
actual `Listener` local and root coordinates in LTR and RTL without rebuilding.
Removing the transition's hit transform makes this acceptance row fail.

## Semantics

### `Semantics` action handlers are owner-local `EventContext` callbacks behind one lane ticket handler per node

**Rule:** the lane mechanism is ADR-0086 §3; how this
widget uses it is local to this crate, so it is recorded here rather than in an
ADR.

**Choice:** the builders are named after the actions they register
(ADR-0203). The payload-free ones — `on_click`, `on_show_context_menu`,
`on_increment`, `on_decrement`, `on_focus`,
`on_blur`, and `expandable`'s pair — take `Fn(&mut EventContext<'_>) -> R`; the
others take their payload typed: `on_set_value` a `&str`,
`on_set_numeric_value` an `f64`, `on_set_scroll_offset` an `Offset<f64>`,
`on_scroll_{left,right,up,down}` the request's `ScrollUnit`,
`on_scroll_into_view` an `Option<Reveal>`. `on_action` takes any
`SemanticsAction` with `Fn(&mut EventContext<'_>, ActionCall)` for what the typed
set does not cover. None needs `Send + Sync`: the closures never reach the
configuration.

**Why the handlers stay owner-local, and where they are stored.**
`SemanticsActionHandler` is an owner-local `Rc` closure that answers whether it did it (`ActionOutcome`)
(`crates/flui-semantics/src/action.rs`), stored in a `SemanticsConfiguration`
that rides in the annotation render object. The handler is never invoked
across a thread. A request is resolved and invoked owner-local, through the
presentation's one door (`PresentationState::dispatch_semantics_action`, which
tells the tap regions of an activation first, ADR-0424 §6), and the UI runtime
drains it at a frame boundary, inside its entry; an accessibility adapter sends a
`SemanticsActionRequest`, not the handler. The widget keeps its closures and its
`WriterSource` in the interaction lane as one table per node, stores only the
lane's ticket on the render object (`SemanticsActionRoute`), and advertises
every action through one handler that holds the ticket and resolves it when
invoked. A rebuild replaces the table under the same ticket and reuses the same
handler, so the configuration compares equal and raises no semantics update. This is the shape the surveyed frameworks
point at — none puts `Send` on the handler; Bevy, Iced, Slint and Dioxus/Blitz
put it on something the widget owns — reached through ADR-0086's lane payload.

**Consequences, named rather than left to be discovered:**

- **The ordinary "activation toggles this control's own state" closure is a
  signal write.** `on_increment(move |ctx| value.update(ctx, |v| *v += 1))`
  (`an_action_handler_writes_a_signal_and_rebuilds_its_reader`); a refused
  write is reported, not panicked
  (`a_refused_write_in_an_action_handler_is_reported_not_panicked`).
- **An action invoked outside its UI runtime is dropped with a warning.** A caller
  that holds a `SemanticsActionInvocation` and invokes it with no UI runtime entered
  has no owner to run the closure in
  (`an_action_invoked_outside_its_ui_runtime_is_dropped_with_a_warning`). A node
  mounted in a detached render-object context advertises none of these
  actions, so no platform sees a control nothing can run
  (`a_detached_mount_advertises_no_actions`). Unmount releases the node's
  table from the lane, closures and their captures with it
  (`unmounting_a_node_releases_its_action_table`; a `DropTarget`'s receiver the
  same way, `unmounting_a_target_releases_its_receiver`).
- **`Semantics` publishes actions; a control that wants to be activatable
  advertises its own.** `GestureDetector` advertises its own `on_tap` and
  `on_long_press` through these handlers, so they run synchronously in the
  drain, like a raw `Semantics` handler.

**A rebuild with a fresh closure costs no semantics update.** The routed
actions compare their one handler by identity (`RoutedActions`,
`crates/flui-objects/src/proxy/semantics.rs`). The per-node ticket handler is
minted once, at mount, and reused by every update, which replaces only the
lane's table under the same ticket; so a closure literal in `build` leaves the
declared actions equal and the update marks nothing, and the
action runs the rebuilt closure
(`rebuilding_with_fresh_handlers_keeps_the_configuration_and_runs_the_new_one`).

**Builder inventory, and what has no builder.** Every `SemanticsAction` has a
platform route (ADR-0203; `every_action_round_trips_through_accesskit` in
`flui-semantics`). `SetTextSelection` has `on_set_text_selection` (and the
document form `on_set_document_selection`), `ReplaceSelectedText` has
`on_replace_selected_text`, and a custom action has `custom_action` and
`custom_action_when`. `ShowTooltip` and `HideTooltip` have no typed builder: `RawTooltip`, which
handles them, uses `on_action`.

**A payload that did not cross the seam never reaches a handler.** A handler
receives an `ActionCall`, which carries exactly its action's payload; a
platform request without one is refused while it is decoded. `""` and the
origin are both legitimate values a platform can mean, so substituting either
would turn a lost payload into a silent edit or a scroll to the origin — a
wrong result that reads as a right one.

**Tests** (`tests/semantics.rs`), each with what it can fail on:

- `a_covered_retained_form_stays_absent_after_a_late_controller_update`
  observes both assembled semantics and actual owner-flush packets. Queries
  follow the current root's child links, so disconnected historical payloads
  cannot count as exposed controls. A focused retained form disappears under
  an opaque entry, remains absent after a real controller notification without
  forcing the root dirty, refuses its old action and returns with its draft and
  action intact. This is a headless overlay contract; it does not establish
  native adapter behavior or elapsed route-transition completion.
- `a_tap_handler_round_trips_from_a_platform_click_to_the_callback` — the
  acceptance test, and it asserts both halves: the node *tells* the platform the
  action exists (`supports_action(Action::Click)`) and pressing it *runs* the
  callback exactly once. A node passing only the first half is the dead control
  this surface exists to rule out.
- The negative control — a node with no tap handler advertises no click — so
  the advertise half is not satisfied by a node that advertises everything.
  **Unasserted:** no test pins this.
- The payload path — a set-value request carries its text into the handler —
  which no payload-free test reaches. **Unasserted:** no test pins this.
- `a_set_value_request_without_its_text_is_refused_rather_than_emptied` — a
  request that lost its payload is refused while it is decoded, and the
  handler does not run.
- That every action routes back from the platform, and that a new upstream
  AccessKit action stops `semantics_action_for` compiling, is pinned in
  `flui-semantics` (`every_action_round_trips_through_accesskit`).
- `block_user_actions` refusing a click the node still holds a handler for, in
  both halves. The refusal half: the request errors *and* the handler does not
  run. The advertise half: the blocked node does **not** advertise the click —
  `blocks_user_actions` narrows the effective action set that snapshot export and
  input dispatch both consult, so the node is invisible to assistive technology
  instead of a control it can see and press to no effect.
  **Unasserted:** no test pins this.

### Accessibility of hidden retained children

`Visibility::maintain_size` preserves layout while hidden, with child semantics
excluded by default. `maintain_semantics` explicitly retains accessibility and
requires `maintain_size`, so the retained child keeps its normal geometry.
Pointer interactivity and focus remain independently configured. The composed
`VisibilityGate` forwards retention to `RenderVisibility`'s existing child
visitation hook; it also provides the same default and opt-in when used directly.
No global rule ties paint suppression to semantics suppression.

`retained_visibility_hides_child_semantics_by_default` pins the visible premise
and hidden default in the assembled a11y tree.
`retained_visibility_updates_semantics_without_changing_layout` updates a
mounted widget through visible, hidden and explicitly retained configurations,
asserting the child's accessibility label and unchanged allocated size.

## Gestures

### `RawGestureDetector` reconfigures recognizers in place

A factory is matched to a live recognizer by its type and optional
`ViewKey`; several factories with the same pair match the live recognizers in
list order. A matched factory's `update` reconfigures the recognizer, so a
contact in progress keeps its arena membership and accumulated state across a
parent rebuild. Unmatched factories `create` before anything is committed (a
panicking `create` leaves the mounted set intact); the new list is committed
before retired recognizers are cancelled and before any `update` runs. A
scope whose gesture settings change, or that hands out an arena handle
admitting elsewhere (`GestureArena::admits_like`: another arena, composition
branch or `PanClaim` region), rebuilds every recognizer, as `GestureDetector`,
`Draggable` and the back gesture do; `PanClaimRegion` keeps one handle while
its claim and the enclosing handle stay, so its rebuild rebuilds nothing
(`recognizers_follow_a_changed_arena_scope`). The recognizer type is an associated type of the
factory, so `update` receives `&Self::Recognizer` without a caller-side
downcast; the private erasure downcasts once against the factory's own type.

The flui-sdk surface test pins it: `a_rebuild_mid_gesture_keeps_the_drag`,
`update_applies_the_new_configuration_to_the_live_recognizer`,
`a_removed_factory_cancels_its_recognizer` and
`keyed_factories_keep_their_recognizers_when_reordered`.

### `GestureDetector` is typed slots over `RawGestureDetector`

`GestureDetector` recognizes nothing itself. Each configured slot becomes one
keyed factory of the `RawGestureDetector` it builds: the press group (tap,
secondary tap, long press, double tap), the multi-contact tap, the force press,
the one `DragSlot` and the one `TransformSlot`. A key is the configuration the
recognizer is built with (the press group's shape, a drag's axis, devices and
strategy, a force press's thresholds, a multi-tap count, the transform's start
mode) plus a counter the consumer's recognizer owner advances, so a rebuild
that changes it replaces that recognizer through the raw detector's
commit-then-cancel order and any other rebuild keeps the contact in progress.

The callbacks live in the detector's state and are refreshed on every build;
recognizers read them at event time. A cancellation that a replacement
causes therefore reports to the current callbacks, and a cleared slot's
recognizer is retired without invoking the callbacks just removed. The
factories' `update` has nothing to apply.

The press group is one recognizer over a `RecognizerSet` of its members, so
the tap and double tap share the `RequireFailure` composition that keeps a
lone tap waiting for the double tap to fail; it is composed only when both are
mounted. A detector has one drag slot, which makes two drag families
competing for one motion on one detector unrepresentable (a free pan already
spans both axes); detectors nested in the tree still compete under ADR-0208
rule 2. The native trackpad pinch reaches the transform recognizer through
the raw detector's crate-private pan-zoom claim, leaf first, while the
recognizers receive contacts only. One Euro smoothing is a scope setting the
recognizers read at admission, so a drag slot publishes smoothed positions
whenever its scope selects them.

`GestureDetector` is a mechanism, not a behavioural widget, so it neither
takes nor offers `GestureAlternatives` (ADR-0216 §1): a behavioural widget
takes the alternatives in its constructor and mounts the detector inside them,
and the detector's taps and long presses reach assistive technology directly.

Pinned by `a_vertical_drag_slot_claims_only_vertical_motion`,
`two_contacts_released_together_fire_on_multi_tap`,
`a_pressure_contact_starts_peaks_and_ends_a_force_press`,
`scoped_position_smoothing_reaches_drag_slot_updates`,
`clearing_pan_callbacks_mid_drag_still_finishes_the_drag`,
`mounted_drag_policy_replaces_targets_before_cancellation_and_recovers`, the
`authored_settings_*` rows, and, for the dismiss axis,
`a_vertical_dismissible_leaves_a_horizontal_drag_to_its_ancestor`.

### Gesture alternatives perform one intent on every path

A behavioural widget's constructor takes a `GestureAlternatives` (ADR-0216).
Its commands live inside the `Alternative` — a `ControlSpec`'s controls or a
`MenuSpec`'s items — so no command can exist without its single-pointer path,
and `GestureAlternatives::try_new` refuses an empty or repeated label, which
assistive technology could not tell apart. Each command is an `Intent`
resolved through the `Actions` chain where the alternatives are mounted: the
gesture through `CommandHandle::perform` (from `handle(ctx)` in the widget's
`build`), the row's custom action, the command's keys through a `Shortcuts`
around the row's `Focus`, the control's press and the menu item's
`MenuItem::perform`. A command whose intent opens fields (`#[derive(Intent)]`, ADR-0526)
offers them with its custom action; it reads what a call gives into a copy of the
intent and performs that, and one filled with a value out of its own bounds is
offered to nobody and does nothing on any path. A command's key that the platform reserves (traversal,
Escape, Back, the context menu, closing a window or tab, typing and text editing, including the
Cocoa Control-letter bindings) is dropped with a `flui.a11y` warning;
`ShowContextMenuIntent`'s keys are root bindings of `DefaultFocusTraversal`
(Menu and Shift+F10, Control+Enter on Apple platforms), and the in-crate
`gesture_key_collision_table` checks every platform's defaults against the
reserved table, which only the running platform's mounted tree could reach:
the menu keys open the menu and nothing else, `RefreshIntent`'s keys take nothing reserved, and the keys
`InteractiveViewer` and `AnchoredDrag` bind themselves (zoom, the anchor
arrows) take at most what a focused field keeps first, never traversal,
Escape, Back or closing.

A menu opens on a secondary click (a mouse's, a pen's or a virtual
pointer's), on a touch or pen long press that
joins the arena as a `Sequenced` hold, on the menu keys, on `ShowContextMenu`,
and from a control that keyboard or assistive-technology focus in the row
reveals and that stays until focus leaves the row or a pointer presses the
row off it: a pointer press ends the visible focus before it reaches the
control, so a control that hid with the focus ring could not be pressed, and
one left over the row would hide its trailing edge from the row's gesture.
The ring sits behind the control and takes no pointer input, so the row's
gesture works with focus in the row. A mouse has no long press, so a mouse
drag of the same row meets no competitor. The menu itself is the
`MenuSpec`'s presenter. The long press
is one `Sequenced` hold for the row and the long-press drags beneath it: a
`Draggable` with `DragTrigger::LongPress` under a menu (or whose own commands
are a menu) joins that hold's successor branch instead of composing a hold of
its own, and a finger that opened the menu and then moves past the pan slop
hands its contact to the drag and closes the menu through `MenuSpec::dismiss`;
with no drag beneath, the menu stays
(`a_held_press_moved_past_the_slop_closes_the_menu_and_drags`). Controls are
drawn at least the touch minimum target square, so a window edge cannot clip
them. A visible-control row keeps the kind of constraint it receives (a tight
width fills, a loose one takes the content's width) through a
`LayoutBuilder`, which costs the row its intrinsic dimensions; a menu row
stacks its focus decorations over the content, which keeps its constraints
and its element. Announcements go through the owner announcer (`BuildContext::announcer`),
whose live-region nodes `assert_gesture_alternatives` compares across paths.
Pinned by the `gesture_alternatives` family in `tests/contracts.rs` and by
`a_package_gesture_widget_reaches_its_intent_on_every_path` in flui-sdk.

An `Alternative::Companion` draws no control: its `CompanionSpec` holds the
commands and a `CompanionLink<I>`, an `Rc` registry of resolvers
(`Fn(&I) -> Option<SemanticsAnchor>`) that the owner of the shared state makes
and a companion widget registers on while it is mounted. A
`CompanionRegistration` withdraws by registration id when it drops (ids are
never reused, and exhausting them panics rather than wraps). The registry is
borrowed only to push, remove or snapshot: `CompanionSpec::node_for` clones the
resolvers out before running the first, and a withdrawn entry is dropped after
the borrow ends, so a resolver or the captures of a leaving registration may
register, leave and read the link
(`a_companion_link_follows_its_registrations`). A read answers for the
companions registered when it began. The alternatives are checked twice: a
post-frame callback queued by `init_state` warns on `flui.a11y` when the link
has no registration by then (the companion may mount before or after the
behavioural widget in the same frame, which is why the question waits for the
frame to end; `unfulfilled_companion_alternatives_are_reported`), and
`assert_gesture_alternatives` resolves the anchor in the published tree and
activates that node. The type erasure sits in `CompanionSpec` so that
`Alternative` stays one non-generic enum; `GestureAlternatives::try_new` refuses a
command whose intent is not the link's (`ForeignIntent`). Rows:
`page_view_with_buttons_beside_it`, and flui-material's `TabBar` beside a
`TabBarView`.

A widget that answers a fixed intent itself takes its commands' appearance
instead of alternatives: `Draggable` a `DragCommands` (cut, optional copy) and
`DropTarget` a `DropCommands` (paste), each a `CommandAppearance` and an
`AlternativeKind`. The widget pairs each with `CopySelectionTextIntent` or
`PasteTextIntent` and builds the `GestureAlternatives`, so an alternative
performing another intent, which its own action would never answer, cannot be
written (`the_alternatives_perform_the_transfer_the_drag_would`). `Dismissible`
and `SwipeActions` keep taking commands: the caller chooses the intent their
gesture performs, and the gesture performs the first command of the same
alternatives.

The input-path matrix (ADR-0216) is one row per behavioural widget: a test
that reaches the widget's intent by its gesture and by every alternative path
(the semantics custom action, the keys, the visible control or the menu
pressed with a mouse, a finger and a virtual pointer, and under reduced
motion), through `assert_gesture_alternatives` or, for a pair of widgets, the
same paths driven by hand:

| Widget | Rows (`flui-widgets` tests unless named) |
|--------|------|
| `Dismissible` | `dismissible_with_a_visible_control`, `dismissible_with_a_context_menu` |
| `SwipeActions` | `swipe_actions_with_visible_controls`, `swipe_actions_with_the_plain_context_menu`, `swipe_actions_with_a_presented_menu` |
| `ContextMenuArea` | `context_menu_area`, `context_menu_area_right_to_left` |
| `ReorderableList`, `ReorderableGrid` | `reorderable_list`, `reorderable_grid` |
| `Draggable` with `DropTarget` | `draggable_and_drop_target_by_every_path` |
| `RefreshIndicator` | `refresh_indicator_with_a_visible_control` |
| `PageView` | `page_view_with_page_controls`, `page_view_with_buttons_beside_it` |
| `InteractiveViewer` | `interactive_viewer_with_pan_controls`, `interactive_viewer_with_zoom_controls` |
| `AnchoredDrag` | `anchored_drag_with_anchor_controls` |
| flui-material's `TabBarView` | `tab_bar_view_with_its_tab_bar`, `tab_bar_view_without_a_tab_bar` (flui-material) |
| a package's own behavioural widget | `a_package_gesture_widget_reaches_its_intent_on_every_path` (flui-sdk) |

`GestureDetector` takes no alternatives: it is the raw recognizer layer a
behavioural widget builds on, and its `on_long_press` reaches assistive
technology only as `ShowContextMenu`. What the matrix cannot show is delivery through
a platform adapter: no AccessKit adapter routes custom actions or
`ShowContextMenu` yet ([gaps](../../docs/gaps.md#no-accessibility-on-mobile-and-the-web)), so the focus-revealed
control stays on every menu.

### Mounted gesture policy ownership

`RawGestureDetector` (and through it every `GestureDetector`), `Draggable` and
the navigator's edge-swipe detector acquire the resolved
`GestureSettingsProvider` in lifecycle hooks. Live host publication
updates that same provider; recognizers snapshot policy at admission and retain
it through the contact or candidate's terminal event. An authored fixed profile
or a different source identity replaces the owning recognizers instead. Equal
profiles and the same live source preserve active work.

Mounted listeners retain private weak attachments. Replacement commits every
incoming owner and target before cancelling outgoing owners, so cached routes
cannot reach a retired actor. Disposal revokes admission before cleanup.
`authored_settings_replace_active_owners_and_preserve_equal_profiles`,
`authored_settings_retire_tap_candidates_and_deadlines` and
`authored_settings_retire_native_scale_session_before_fresh_admission` pin the
six detector families. `draggable_reads_admission_profiles_and_retires_authored_owners`
and `replacing_authored_back_swipe_policy_cancels_the_outgoing_contact` cover
the direct consumers and their next healthy operation.

The back-swipe settle converts the admitted fling vector's signed horizontal
component to route widths per second, then applies directionality. Raw measured
velocity remains available for reporting; `Draggable` reports it without an
internal inertial animation. `mounted_back_swipe_settle_uses_the_admitted_fling_bound`
pins retained policy and the subsequent contact's fresh bound against actual
mounted route transitions.

Native scale Begin stages the actor's immutable profile without claiming the
stream or delivering recognized callbacks. The actor's typed disposition
distinguishes dormant admission from refusal and recognized handling. A Begin
refused while touch contacts are active remains refused until its terminal
event; a later Update cannot revive that session after touch release. Admitted
dormant End and cancellation retire the actor before an independent Update can
start. `mounted_native_begin_retains_estimator_before_first_claim` pins the
estimator at Begin, identity updates and unclaimed terminal cleanup;
`mounted_native_begin_refused_by_touch_cannot_claim_after_touch_terminal` pins
refusal, standalone updates and fresh-session recovery.

## Drag and drop

### `DropTarget` registers one `DropReceiver` for its whole life

**Choice:** the target's state owns one `Rc` receiver (implementing
`flui_interaction::drag::DropReceiver`) that holds the current build's
callbacks, the hover standing of every drag over it, and the element's
`RebuildHandle` and `WriterSource`. Its anchor registers that receiver in the
owner's interaction lane once, as a `DropReceiverSlot`, and tags its render
node with the lane's `LocalPayloadTarget` ticket; a build refreshes the
callbacks inside the receiver and never registers another.

**Why one receiver:** the drag machinery identifies a receiver by its ticket
holding the same receiver (ADR-0211 §5). A target that registered a fresh
receiver per build would be a new receiver to every drag over it: one leave,
one enter, a lost spring-loading clock and a dropped acceptance on each
rebuild, and a rebuild is exactly what its builder's `DropHover` causes.

**Consequences:** the payload a hit test carries is only the owner-local ticket, while the
callbacks stay registered once in the lane and take
`&mut EventContext` (ADR-0086 §3, ADR-0323 §1). `accept` is a query asked at every enter and
move and takes no `EventContext`; `on_drop` and the spring-loading callback run
inside the drag's dispatch, so a drop lands before the source's
`on_drag_end`. Unmounting the target unregisters the ticket, which the drag
machinery treats as the receiver leaving: one leave at the next move or tick,
never a drop. The anchor tags itself `HitTestBehavior::Translucent` so
targets beneath it are found too. **Tests:** `spring_loading_fires_once_per_hover`,
`a_target_removed_mid_drag_takes_no_drop`,
`unmounting_a_target_releases_its_receiver`,
`a_drag_drops_on_the_target_that_accepted_its_last_move`.

### A paste drops at the target's reading-start top corner

**Choice:** the cut, copy and paste that reach a drop from the keyboard and
assistive technology drop at the target's top-left, or its top-right in a
right-to-left locale, in both its own space and the window's.

**Why:** a paste has no pointer. A receiver that turns the drop point into an
insertion position (a list, a canvas) then inserts at the start in reading
order, which is where a keyboard user expects pasted content, and does so
alike in both directions; the centre would land in the middle of a list. The
target learns its node from a payload-free probe mounted under its anchor,
whose `find_render_object()` is the anchor's, and maps the corner through
`PipelineOwner::local_to_global`, so the corner is right under ancestor
transforms. **Test:** `a_paste_drops_at_the_targets_reading_start_corner`.

### `Draggable`'s feedback follows the pointer's window position

**Choice:** the feedback is an overlay entry positioned at the drag's window
position, read from the session's `moved` reports, minus the overlay's own
window origin and the grab offset of the anchor (`DragAnchor::Child` keeps
where the child was pressed, `DragAnchor::Pointer` puts the pointer at the
feedback's corner). The entry learns the overlay's node the way the paste
probe does, and the origin is mapped through `PipelineOwner::local_to_global`.

**Why:** the session's positions are window positions (the recognizer reports
the platform's root-space position), and the feedback must sit
under the pointer wherever the overlay is. Every session has its own entry,
removed when the session ends or when the operating system takes the drag and
draws its own image. The feedback takes no pointer input, so the targets
beneath it are found. **Test:** `a_drag_drops_on_the_target_that_accepted_its_last_move`.

### A drag reports to the `on_drag_end` it started with

**Choice:** each session of a `Draggable` keeps the `on_drag_end` of the
build that started it, and its end, a drop with the action a target took or a
cancel, goes to that callback; the items are also made once, at the start.

**Why:** an unkeyed list that loses an item mid-drag hands the dragged item's
mounted draggable to the next item. Reading the live callback at the end would
tell the next item that it was moved, and a source that removes a moved item
would delete the wrong one. The callback takes one `DragOutcome`, the shape
`callback_with` fixes for a `let`-bound closure.
**Test:** `a_drag_reports_to_the_callbacks_it_started_with`.

### A dragged row keeps itself alive while its drag runs

**Choice:** a `Draggable` acquires a `KeepAliveHandle` in its lifecycle hooks
and holds one lease from the start of its first live drag (a held cut or copy
included) to the end of its last. A lazy list that scrolls the row out of its
cache band, by the drag's own autoscroll or otherwise, skips it in band
eviction, so the row keeps its state and its sessions, and the drag still
drops. Disposal, which cancels the drags, comes only from removing the row
or its list.

**Why:** the drag's feedback is drawn in the overlay, so the row needs its
state, not a layout: the plain keep-alive hold is enough, and the pinned slot
that lays a focused row out beyond the band is not needed for it.
**Test:** `a_dragged_row_scrolled_out_of_a_lazy_list_keeps_its_drag`.

## Context menus

### A tooltip shows for a reason, and one place weighs them

**Choice:** everything that happens to a `RawTooltip` changes one of its reasons to show (the pointer on
the view or on the tip, a focus that shows, a finger that holds the view, assistive technology that
asked) and calls `Tip::reconsider`, which alone opens, waits and closes. A press and Escape dismiss the
tip until a new reason comes, so one that stays does not bring it back.

The tip is an entry of the nearest `Overlay`, pinned to a leader around the view: it moves with a page
that scrolls. The overlay keeps the one tip that is open and when the last one closed, so the next along
a toolbar shows without a wait. A tooltip gives itself to those below it (`provide`), and the
inner one covers the outer for the pointer and the focus separately.

Escape is heard by a key handler of the focus manager that lives as long as the tip shows, before
the focused view: the key takes the tip away and is used up, so the dialog around stays open.

Against Flutter's `RawTooltip` (flutter/flutter@3.50.4
`packages/flutter/lib/src/widgets/raw_tooltip.dart`), the tip also shows for the keyboard and for assistive
technology, and the pointer rests before the first.

**Semantics:** the words are an annotation the child's node takes; the tip itself is left out of the
tree. A leaf that nothing else names is published with them as its name, and words that are
already the name are not published twice.

**Tests:** `tests/tooltip.rs`.

### `ContextMenuArea` shows its menu as a popup route

`ContextMenuArea` is the theme-free menu: it mounts `GestureAlternatives`
with an `Alternative::ContextMenu` whose presenter it is, so every trigger is
the alternatives' and there is no second trigger path. The whole area is hit
(an opaque `Listener` over its content), so a click on a part its content
does not paint still opens the menu. A request becomes a zero-duration,
barrier-dismissible `PopupRoute` on the nearest navigator, which already owns
what a menu needs: focus moves into it (the route's first focus lands on the
first item), Tab cycles inside its scope, Escape is the scope's
`DismissIntent`, a tap outside hits the barrier (a button named "Dismiss menu" where the
screen reader dismisses through it), closing restores the focus
the area's route remembered, and the page below is hidden from assistive
technology while the menu is up. The area therefore needs a `Navigator`
above it; without one a request is a `flui.a11y` warning. The panel is a
`Menu` node of `MenuItem` rows, each at least the touch minimum target high,
as wide as the widest item (`IntrinsicWidth`); Down and Up wrap, Home and End
go to the ends, Enter, Space and a click choose. Choosing closes the menu
before the command runs, so a panicking command leaves no menu open; the
panic reaches the caller. Unmounting the area removes its route.

A menu longer than its room scrolls inside its surface (`SingleChildScrollView::part_of_menu`). The
scroll view takes neither the focus nor a key, so the arrows go from line to line and Space chooses,
and while the lines fit it is no scroll view to a finger or a screen reader. A scroll that starts
closes the submenus of that menu, whose lines go away from them; a key that opens the submenu of a
line out of view brings the line back first. Pinned by `a_menu_longer_than_the_window_scrolls`,
`a_submenu_of_a_menu_that_scrolls_stands_beside_its_line`, `a_dragged_menu_keeps_its_keys`,
`a_key_opens_the_submenu_of_a_line_scrolled_out_of_view` and `a_submenu_that_scrolls_stays_open` in
`tests/submenus.rs`.

The menu hangs from the pointer, or from the area's bounds for a key or
assistive technology, growing towards the reading direction's trailing side
and down. Its route places it by a `PopupPlacement` (`PopupRoute::anchored`): on a popup of the
window, on the monitor the anchor is on, where the window reports its screen, or where the compositor
puts it, where one does and the window reports its output, the route then going
as the window moves, is resized or leaves the screen, as that monitor goes, or as the user presses in
another window (ADR-0536 §9);
elsewhere inside the overlay
less the keyboard and the safe area (`PlacementArea::of`), from the anchor's
trailing edge where it would run past the area, over the anchor where there
is no room under it, and, with room on neither side, at its full size on the
side with more room, kept inside the area. Once over the anchor it stays
there until under the anchor has room to spare again. The anchor is
converted from root coordinates into the overlay's space through the render
node every serving `Overlay` publishes (an `AnchoredBox` around its
theater), so a navigator that does not start at the window's corner still
places the menu at the pointer. The overlay does not inherit the area's
`Directionality`, so the panel takes the area's direction explicitly. There
is no type-ahead and no press-drag-release selection after a long press; the
design packages style the panel. Pinned by the `context_menu_area` family in
`tests/contracts.rs` (`the_menu_opens_where_the_pointer_points`,
`the_menu_keeps_clear_of_the_safe_area_and_overlaps_on_the_roomier_side`,
`the_menu_keeps_its_side_until_its_preferred_side_has_room_to_spare`,
`the_menu_keeps_its_side_across_the_rebuilds_a_keyboard_causes`,
`the_menu_opens_below_the_row_for_assistive_technology`,
`arrow_keys_home_and_end_move_between_items`,
`escape_and_an_outside_tap_close_the_menu_and_restore_focus`,
`the_menu_closes_when_its_area_unmounts`,
`items_read_in_the_area_direction`, `a_panicking_item_leaves_no_menu_open`,
`assistive_technology_reads_a_menu_of_menu_items`) and by its matrix rows
`context_menu_area` and `context_menu_area_right_to_left` in the
`gesture_alternatives` family.

## Focus, actions and keyboard

### Actions are invoked with the key event's `EventContext`

**Choice:** `Action::invoke(&self, ctx: &mut EventContext<'_>, intent: &T)`; the
`Shortcuts` key handler passes its own `ctx`, as `CallbackShortcuts` passes it
to its bindings (ADR-0086). `Actions` has no `maybe_invoke`: a caller could hold
a `BuildContext` only in `build`, which has no event context, and a write there is
refused. The one invoker resolved at build time and called from an event is a
gesture's `CommandHandle` ("Gesture alternatives perform one intent on every
path"). `is_enabled` and `to_key_event_result` are queries.
**Tests:** `tests/actions.rs` (resolution through key dispatch),
`tests/shortcuts.rs`'s `event_context_tests`.

### `SingleActivator` compares ASCII letters without case

**Choice:** `Key::Character` carries what the key produced, so Caps
Lock turns Ctrl+C into a `"C"` event. A single ASCII letter trigger therefore
matches either case; the exact Shift comparison still tells Ctrl+Shift+C
apart. `character_ignoring_shift` is a separate character-only constructor:
Shift may be held or released, while interpreted Control, Alt and Meta remain exact. A
named key cannot acquire that policy. `Slider` consumes logical `+` and `-`
through this constructor, including characters produced by native Shift key
translation. ADR-0156 states the Shift policy of this constructor.
**Asserted:** `a_shift_produced_character_matches_when_shift_is_ignored` and
`slider_focus_keys_and_semantic_actions_share_controlled_proposals`.

### Observed modifiers are distinct from keyboard command dimensions

ADR-0201 preserves raw input while one private widget projection supplies the
command dimensions used by SingleActivator, EditableText and Slider. Explicit
AltGraph excludes Control/Alt aliases and retains Meta/Shift; toggles, Fn and
Symbol are not additional command requirements. Produced-character triggers can
still work on nontext controls, including Slider +/-.

An Active source composition leaves ordinary framework shortcuts and control or
field keyboard edits/submission unclaimed for native defaults. A controller's
composition guards remain independently authoritative. Without explicit AltGraph,
the field's conservative Ctrl+Alt text fallback remains a documented cost; a
real extra Control+AltGraph is likewise indistinguishable from aliases through
ordinary activators. Raw observations and authored raw Focus handlers are intact.
This does not complete native provenance or Web IME transport.

The public rows in `text_editing`, `focus_actions_and_shortcuts` and
`controlled_slider_input_and_geometry` cover actual field text/selection,
primary-focus actions, both shortcut forms, source composition, default refusal,
glyph/Meta/Shift policy, word movement, locks and Slider proposals. The
`keyboard_modifiers` module supplies these table rows through public runtime and
mounted-consumer seams.

### `RawButton` is a widgets-layer button whose press writes through `EventContext`

**Choice:** `RawButton` is a theme-free press target, so an application that
uses no design system has a button, and its `on_pressed` takes
`Fn(&mut EventContext<'_>)`, the typed write capability of ADR-0086. In place of a callback it
performs an `Intent` (`performs`, ADR-0526 §5): both are one `Press`, and `Press::host` gives
the control the press bound to the action above it, or none while that cannot be done, which
for `RawButton` and every button of the catalogs is being disabled. With a callback it is
stateless and builds one `InteractiveNode` (`interaction/node.rs`,
`#[doc(hidden)]` for the official catalogs, outside every prelude; ADR-0322 §1): one element and one `RenderInteractive` that carry what the
wrappers `Semantics`, `GestureDetector`, `Actions`, `Focus` and `FocusRing`
carry, on the hosts those wrappers run on (`FocusHost`, `RecognizerHost`). The
node is hit opaquely and mounts the tap recognizer a `GestureDetector` would;
its semantics are
`Semantics::new().container(true).role(SemanticsRole::Button).enabled(press.is_some())`,
then the click its tap gives, then the focus state. The gesture arena's
lower-level callback aliases do not change (ADR-0086 §4). Without a press
the node is disabled and advertises no click, and a tap does nothing. A press
may return a write's `Result`; a refused write is logged on `flui.signals`.
The node binds `ActivateIntent` and `ButtonActivateIntent` to the press and
consumes `ActivationPressIntent` (Space's key-down); its focus node records
those bindings, can take focus only with a press, and the node paints the
focus ring while focus is visible. Without a press the bindings are
declared but disabled, so an activation key stops there and bubbles unconsumed
instead of pressing an enclosing control. The button draws no pressed or hovered look:
it writes its interaction states to the `WidgetStatesController` of `states_controller`, which a design system draws from. **Tests:**
`tests/raw_button.rs` (`raw_button_press_is_reachable_through_a_platform_click`,
`a_refused_write_in_a_press_is_reported_not_panicked`,
`raw_button_activates_from_the_keyboard`, which also pins that a button without
`on_pressed` is no Tab stop; `raw_button_a11y_tree_matches_wrappers`, which pins
the tree against the wrappers enabled and disabled, so a button without
`on_pressed` advertises no click;
`raw_button_in_scrollable_contests_like_gesture_detector` and
`nested_raw_button_contests_like_gesture_detector`) and
`perf_raw_button_over_text` in `tests/perf.rs` for what a button adds to its
child.

### A focus edge updates the focus state's readers, not the subtree under it

**Choice:** `Focus` and `FocusScope` still rebuild on every edge of their node (the
provider's revision is how readers of `Focus::of(ctx).has_focus()` stay current), and
that rebuild touches nothing it does not own, in two ways. `Focus` always puts its child
under one `Semantics` and changes only its configuration with whether the node can take
focus, so a page that becomes unfocusable (a popup route over it) keeps every element
under each `Focus`, and a gesture in flight under it, such as a long-press drag handed off
from a context menu. And the child a rebuilt `Focus`/`FocusScope` hands back is the view
it was given, which an element holding it does not build again (ADR-0245), so the first
focus gain of an app, which a `Scrollable`'s drag start causes, does not rebuild the app
root under the contact: a root making a `ScrollController` in `build` keeps its drag.

**Why:** the alternatives were notifying readers through a listenable outside the
widget, which still leaves the `Semantics` wrapper rebuilding its child with the
focused flag, or giving `Focus` a bespoke skip; the reconciler's identity check fixes
every wrapper that rebuilds for its own reasons (`Navigator`, `Theme`, animations), not
just this one. **Tests:** `a_focus_keeps_its_subtree_when_it_stops_being_focusable`,
`the_first_focus_gain_does_not_rebuild_the_app_under_a_drag`,
`a_held_press_moved_past_the_slop_closes_the_menu_and_drags` (a real `ContextMenuArea`
around a long-press `Draggable`).

### Shown focus is revealed through the scopes above it

**Choice:** a `Focus` whose node takes the primary focus while focus is shown
(`FocusNode::has_visible_focus`: traversal, assistive focus, or a key since the last pointer
press) hands its measured rectangle to the nearest crate-private `FocusRevealScope`
(`interaction/focus_reveal.rs`) on that edge; a node not laid out yet reveals nothing. A
`Scrollable` is such a scope: it moves by the semantic mover with `ScrollCause::Programmatic`
(so the move is a step of the channel, and a snap policy still rests it on a page), then hands
the rectangle, shifted by what actually moved and clipped to its viewport (its own focus
node's rectangle), to the scope above; a `CollapsingHeader` expands for content it clips and
hands on the same way. The handed-on rectangle is the target's visible part rather than
ADR-0168's whole inner viewport, so an inner viewport taller than the outer one does not pull
the outer one off the focused row. All rectangles come from the last layout, which each
scope's own move does not change for the scopes above. Each scope's move is a programmatic
sequence of its own through its own chain, never a remainder of the move below it (ADR-0209
§3). **Tests:** `collapsing_header_reveals_focused_row_from_tab_and_assistive_request`,
`a_nested_reveal_moves_each_ancestor_in_a_sequence_of_its_own`.

### A lazy list is one Tab stop, and its focused row stays built

**Choice:** `ListView::focusable`, `GridView::focusable` and `FocusableSliver` put the rows'
host under one list node (`scroll/list_focus.rs`), a `Focus` registered as a traversal entry
(ADR-0026), so Tab stops at the list once and enters on the row it remembers, or on the first
visible one. The list node's keys move focus between rows: the arrows along the scroll axis,
Page Up/Down by a page, Home/End to the ends, and over a grid the cross-axis arrows along a row
of tiles. A target row that is built takes focus at once; one that is not is remembered, the
list scrolls to its offset, and the row's `ListItemFocus` marker focuses it when it mounts. The
marker pins its row (`KeepAliveHandle::pin`, ADR-0265) while the row holds focus or is the
remembered row, so a row the pointer scrolls away stays built, focused and announced; the bound
on built rows is the band, the cache and one pinned row. A list with nothing in it is one
focusable node named by its `empty_label`, or by its `semantics_label` when it has none.

**Why:** a Tab stop per row makes a 10 000-row list 10 000 stops, and a focused row disposed when
it leaves the band loses focus and its announcement, as Flutter's list does; growing the band to
reach the row builds every row between the viewport and it (ADR-0265). **Tests:**
`list_keyboard_navigation`, `focused_row_is_pinned_while_scrolled_away`,
`sliver_keyboard_navigation`, `grid_keyboard_navigation`, and for the pin itself
`a_pinned_row_stays_announced_until_its_pin_is_released`.

### The focus ring is two bands inside the control, shown only for visible focus

**Choice:** an interactive control built with `InteractiveNode::focus_ring` (as `InkWell` is) with the control's outline sets
its `RenderInteractive`'s ring while its node has visible focus (a key, traversal or assistive
technology moved it), so a pointer press leaves no ring; the `FocusRing` widget draws the same
bands around any child under a `Focus`. The ring is painted after the child and inside the
control's box, so a neighbour painted later cannot cover it: an outer band along the outline and an inner band within it, by
default 2 px black and 3 px white (`FocusRingStyle::BUILT_IN`), so one
band contrasts with any fill and, alone, covers the area WCAG 2.4.13 asks of a focus indicator (a 2 px band along the edge) on a control of at least 24 by 24 px. The style is inherited from `DefaultFocusRingStyle`; Material's
`Theme` installs one from `ThemeData::focus_ring` (its `on_surface` outside its `surface`), and
`InkWell` draws it around buttons, tabs and list rows, while a checkbox, switch or radio draws
the M3 halo from the well's `FocusVisible` state instead.

**Why:** a ring outside the box is clipped by a scroll viewport or covered by the next sibling,
and a single-colour indicator vanishes on a fill of its own colour. **Tests:**
`focus_indicator_follows_input_modality`, `theme_installs_the_focus_ring_style`, and
`focus_indicator_is_painted` (the facade's GPU readback: every band on all four sides, and the pixels whose focused and unfocused
colours differ by 3:1 cover at least a 2 px band along the edge).

## Text and editing

### Editable text separates its document from the visible viewport

A field keeps the measurement of its full document while a displacement shows
the caret: sideways in a field of one line, down its lines in one of many
(ADR-0485). Pointer queries add that displacement; IME
rectangles subtract it and intersect the actual allocated viewport. Exact
queries outside it return `PointOutside`. Glyphs, selection, composition and
caret paint share the viewport clip. The `text_editing` rows
`long_input_reveals_the_caret_and_maps_visible_pointer_positions` and
`editable_paint_places_long_text_under_the_viewport_clip` pin the producer and
paint commands, including RTL and obscured cases.

### A field of many lines scrolls through a position its own layout corrects

`EditableText` owns a `ScrollPosition`, lends it to `RenderEditable` and puts a
`Scrollable` around the field for the finger, the trackpad and the wheel
(`editable_text/field_view.rs`). The field's layout corrects the position by the
least that shows the caret's line, so the frame that paints an edit paints its
caret in view; no callback after the frame scrolls. The scrollable is part of
the control (`Scrollable::part_of_control`): no focus node and no semantics node
of its own, since the field has both. The keys that move by line are one table
by platform (`editable_text/line_keys.rs`); what they do is `RenderEditable`'s
answer, since only the layout knows the lines. The family `many_line_editing`
(`tests/editable_text_lines.rs`) pins each rule.

### A field brings its caret into view in the page after the frame

**Choice:** the scopes around a field (`RevealTarget`: a scrollable, a collapsing header, a scene)
are moved by `editable_text/page_reveal.rs` once a frame is laid out, since a field cannot correct
an ancestor's offset from inside its own layout. It asks for the line of the caret, or the whole
height of a field of one line, as the field takes the focus from the keyboard or the program, as its
caret, text or controller changes, and as the page loses room (`RevealTarget::room`), which is how a
keyboard that a scaffold takes out of the insets is seen. The 20 px above and below the line, as
Flutter's `EditableText.scrollPadding`, go to the scopes beside the rectangle (`clearance`): a
scrollable that moves leaves them, a header that shows the line does not expand for them, and there
are none to the sides, where they would turn the page of a pager.

A scroll takes no room, so the page stays where the user put it: a header answers with its expanded
extent for what is in it, and gives the body under it what it covers of the body. A contact in the
field brings nothing into view, and neither does the focus a field takes by a press on its box or its
padding (`FocusCause::Press`), so no press moves the text from under the finger; room lost meanwhile
is answered when it lifts, unless the field does not show its caret. The cursor-area loop looks at the room while an input method serves the
field; a field that takes no edit has no loop, so a page that loses room does not follow it.

**Tests:** `tests/editable_text_page.rs`.

### Focused document selection uses the normal action chain

`DefaultFocusTraversal` binds `SelectAllTextIntent` to Cmd+A on macOS/iOS and
Ctrl+A elsewhere, using the existing command activator and primary-focus
resolution (ADR-0023, ADR-0079). `EditableText` records its nearest action on
its focus node. Selection covers the complete UTF-8 document, including an
obscured field, without changing text, reporting `on_changed`, or acquiring a
clipboard. The action declines during IME composition and resumes after commit.
Disabled fields cannot retain focus. The `text_editing` family pins this with
`select_all_replaces_the_complete_unicode_document_without_reporting_selection_as_an_edit`,
`select_all_without_a_focused_text_field_leaves_the_key_unconsumed`, and
`select_all_defers_to_an_active_composition_and_recovers_after_commit`.

### A field's value is its text and its placeholders, each with its content

**Choice:** `TextEditingController` holds an `EditingText` (`text/editing_text.rs`, ADR-0452 §9 and
§10): the text, with one U+FFFC where each placeholder stands, and a list of offset, id and content.
`replace` and `insert_placeholder` are its only public writers, so every edit, a key's, a paste's, an
input session's, assistive technology's and `set_text`, decides by one rule which placeholders stay:
the write is narrowed to the stretch it changes, and a placeholder of that stretch stays where the
new text holds as many U+FFFC as the old. A deletion the text shows at more than one place takes the
placeholders of each. A U+FFFC that came with text is a character, so what is a placeholder is read
from the value and never by a scan of the text.

Every holder, the controller, the history, the value a session of the text store opened with and the
change owed to `on_changed`, holds one `Rc` of it (`EditingSnapshot`): a clone
copies nothing, and an edit copies the text and the list once when another holder keeps the older
value. An application's content lives in the value and in the steps of the history that can bring it
back, so nothing of the application's is keyed by the id. Its `Drop` is application code: what a write lets go
of is kept in `Orphans` and dropped once no borrow of the controller or of the store is held. What the
store told the platform (`Told`, `text/text_store.rs`) is text alone: a field that is not focused
reports nothing, and a value kept there would keep the contents of placeholders the field let go. The
view the field hands its element (`EditableTextRenderView`) is text and offsets for the same reason:
an element drops its last view inside its own update.

**What a mounted field shows:** `build_field_view` (`text/editable_text/field_view.rs`) reads all it
needs of the controller first, then asks each placeholder's content for its child with no borrow
held, since `build` is application code and may edit the controller, which builds the field again.
The child is keyed by the placeholder's id, is a merge boundary, so a node of its own under the
field's, and joins no selection area.
An obscured field shows its mask, a text with no placeholder, and asks no content.

**The focus on a chip:** each child stands in a `FocusRevealScope` whose target is the field's own
(`ScrollReveal::of_control`, `scroll/scrollable.rs`), so a chip that takes the focus from the keyboard
is scrolled into the field, of one line or of many, before the scrollables around the field are handed
what it shows.

**A chip and what the field allows:** in a disabled field the child takes no pointer, no focus and no
action of assistive technology (`PlaceholderChild`), and keeps its state. The handle it is built with
(`PlaceholderHandle`) reads from the field whether it takes edits, and refuses to remove the
placeholder while it does not; a build with another answer hands a handle that is not equal to the
last, so a view that compares its handle follows.

**A press on a chip:** the field asks the recognizers under a primary press, below its editable alone,
whether one takes it (`PlaceholderPress`, `text/placeholder_press.rs`). It is the admission of the
field's own tap, double tap and long press, and what the text store tells UIKit's gestures
(`press_target`), so a chip's button hears each tap when its press ends. The raw listener under them
sees every press and places the caret.

**Tests:** `text/editing_text/tests.rs` holds the rule, the allocations and the equality of the value
alone; `tests/editing_value.rs` each writer of a mounted field, the life of a content and what the
clipboard gets; `tests/field_chips.rs` what a field shows for them.

**Rejected:** one id per U+FFFC of the text, a table of contents the application keys by id, and a
`replace` that removes every placeholder of its range (ADR-0452, options 7, 18 and 11).

### The controller keeps the undo history

`TextEditingController` records each change where it is stored: the two functions that write the
value, one for edits and one for a platform session, tell `EditHistory` (`text/edit_history.rs`) of
the committed value and the selection before and after. A key, a paste, an input method and assistive
technology are undone alike, and none of them records anything. A composition is told of only when
it ends, so it is one step, and nothing is undone while one is active. A step keeps what stood at one
place and what replaced it, found around the selections, so of two equal letters the typed one is
taken back. The placeholders of the two are in the step with their ids and contents, so an undo puts
back the one that was there, and a step that put one in or deleted one joins no other. Letters typed
up to the next word join into one step, which holds the selection the first was typed over, as do
characters deleted one after another: each write says how much it put in place of how much, so a word
put in place of a word joins neither, though one letter tells them apart, where the host tells what
was written ([gaps](../../docs/gaps.md#no-text-input-on-mobile-and-the-web)).
A thousand steps are kept, and about a mebibyte of their text. `set_text`, `set_value` and
`clear` put another value in the field and begin another history.

`DefaultFocusTraversal` binds `TextHistoryIntent` as it binds select all, and the field answers it as
a user edit, which `on_changed` hears. The `undo_and_redo` family (`tests/editable_text_history.rs`)
pins the steps, the bounds and the chords, and `tests/editing_model.rs` holds the public calls in any order
to a plain model of the controller.

**Rejected:** a history of whole texts taken on a timer, which keeps a copy of the text for each
pause and undoes whatever happened to fall in it; and recording in the key handler, which misses the
edits of an input method.

### A caret goes to a side of the screen, a selection along the text

Left and Right without Shift move the caret of a field to the side they name, over whatever is
painted there: on in the text or back in it, by the direction of the word
(`TextPainter::step_to_side`). By word a step stops where the text turns. An arrow leaves a selection on
one line at the end painted on that side, and one over several lines at its end in the text; a word key
goes on from the caret, on Apple platforms from that end. Flutter 3.50.4 steps by offset, so over English
in a Hebrew line Left goes right; GTK 4 and Firefox move as FLUI does.

With Shift the moving end goes by offset, in a field and in a `SelectionArea` alike: what is selected
is one stretch of the text, and an end stepped by what is painted makes it jump where the text turns.
Firefox extends by offset too (`bidi.edit.caret_movement_style` 2). Which side is on in the text is how
the paragraph of the anchor reads (`TextPainter::reading_direction`): the way of its words and numbers
where they all read one way, and the application's in one that turns. So English in a right-to-left
application is selected as English is, and Left and Shift+Left can differ only over text painted against
its paragraph. The keys to an end of the line follow the paragraph the same way.

### An Apple field answers the keys of the Cocoa text system

On macOS and iOS a field takes the keys every text field of the system takes: Command with
an arrow to the ends of the line and of the text, Option+Up and Option+Down by paragraph,
Command+Backspace and Command+Delete to the line's start and end, Up and Down to the ends of
a field of one line,
and Control with a letter (A, E, F, B, P, N, V, H, D, K, Y, T, O). Option with Left, Right,
Backspace and Delete goes from word to word over the punctuation between them, to the start of
one or the end of the next (`flui_painting::text_boundaries::previous_lettered_word_start`,
`next_lettered_word_end`), where the other platforms stop at punctuation and go to the start
of the next word. The keys that move or delete are answered by the field's key handler; the
Control chords are bound by `DefaultFocusTraversal` (`editable_text/apple_keys.rs`), so a
`Shortcuts` nearer the field keeps a chord an application binds. What Ctrl+K takes out is kept
by the field, not by the system's shared kill buffer, without the placeholders in it, and a
protected field keeps nothing. The
`apple_text_keys` family (`tests/editable_text_apple_keys.rs`) pins each key.

**Limit:** in a field of one line Up and Down are the field's before they are its ancestors', so that
a form's scroll view does not take them. An ancestor that offers suggestions hears Down with the
caret at the end, and Up only once the caret is at the start: such a control needs a way to hear
these keys first.

### Clipboard bindings come from `DefaultFocusTraversal`

**Choice:** `DefaultFocusTraversal`, which `app_root` installs above every
application root, binds the chords (Cmd with a letter on macOS and iOS, Control
with a letter, Ctrl+Insert and Shift+Insert
elsewhere: a pure table resolved in each build from
`PlatformConvention::of`). The chord resolves at the
primary focus like the traversal keys: an `EditableText` answers it on its own
node, and with no text field focused nothing does, so the chord keeps
bubbling. **Tests:** `tests/editable_text_clipboard.rs`
(`copy_then_paste_round_trips_text_in_an_editable_text`). The platform table
for every target, and a chord left unconsumed with no text field focused:
**Unasserted:** no test pins this.

### `EditableText`'s clipboard actions win over ancestor bindings

**Choice:** `EditableText` layers its actions over the chain at its position
and records the result on its node, so they are the nearest declaration of
the two intent types and an ancestor mapping never replaces them.
**Unasserted:** no test pins this.

### Text from outside keeps the line breaks the field takes

**Choice:** a paste, assistive technology's text and what an input method writes pass one
function (`admitted`, `editable_text/line_keys.rs`): a field of one line drops `\r` and
`\n`, and a field of many lines stores each `\r\n` and `\r` as `\n`, so one
Backspace removes a break whatever system the text came from. An input method's session keeps
its own offsets to its end: the store admits the breaks as it writes the session back, and the
platform then hears of the text the field holds. **Tests:**
`an_input_method_brings_only_the_breaks_the_field_takes`,
`a_paste_keeps_its_breaks_in_a_field_of_many_lines`,
`a_screen_reader_reads_and_writes_a_field_of_many_lines`.

### A placeholder has no form on the clipboard

**Choice:** copy, cut and the primary selection write `TextEditingController::selected_text`, which
leaves placeholders out. A selection of placeholders alone has no text: a copy of it is not
performed, it claims no primary selection, and a cut deletes it at once without asking the clipboard
(ADR-0452 §11). A cut that waits for the clipboard compares the value, ids included, so it deletes no
placeholder it did not cut. **Tests:** `copying_across_a_chip_leaves_it_out`,
`a_cut_removes_the_chips_of_its_selection`, `a_selection_of_chips_alone_claims_no_primary_selection`
(`tests/editing_value.rs`).

### An obscured field is one word

A word key, a double tap and a long press in an obscured field take its whole text for one word:
a stop or a selection inside it would show where the words of a password begin and end.
**Tests:** `word_keys_show_no_word_of_an_obscured_field`,
`a_double_tap_in_an_obscured_field_selects_all_of_it`,
`a_long_press_in_an_obscured_field_selects_all_of_it`.

### An obscured field copies nothing

Copy and cut stay disabled on an obscured `EditableText`, as on `NSSecureTextField`, a
`UITextField` with `isSecureTextEntry` and an Android password field: the key is left
unconsumed and the clipboard untouched. A concealed clipboard entry
(`ClipboardWrite::concealed`, ADR-0152 §6) is an application's own write through
`ClipboardHandle::write`, such as a "copy code" button, not a field's. The `text_editing`
family pins this with
`copy_and_cut_on_an_obscured_field_leave_the_clipboard_untouched_and_the_key_unconsumed`.

### A platform that draws the selection UI owns it while the field holds the input

Who draws a focused field's caret, selection highlight, handles, magnifier and edit menu,
and recognizes the taps, long presses and drags that make its selection, is the answer of
the text-store host that serves it (`TextStoreHost::selection_ui`), which the field reads
through `TextInputHandle::selection_ui` when it attaches its client. iOS's host answers
`SelectionUi::Platform` (its `UITextInteraction`); every other host, a push platform and a
test without a host answer `SelectionUi::Field`. The switch follows the host, not
`PlatformConvention`: a convention says how a platform's own fields look and behave, and an
iOS convention under a host that draws nothing (a test, the Web on an iPhone) still needs the
field's own selection UI. While the platform owns it, `EditableText` paints no caret or
highlight, hides its menu, takes down the handles, magnifier and toolbar a touch of its own
showed and shows none at the end of one under way, and builds no pointer handlers, long
press, double tap or secondary tap; its listener stays opaque, so a touch on the field still
reaches nothing behind it. It keeps painting its text and its composition's underline. One
value owns the state, the field's `PlatformSelection`: the build, the handles and the
magnifier all read it, and losing the input gives the field its own gestures back. The
field's store answers what a press lands on (`TextStore::press_target_at`, asked outside
any lock) with the window's own hit test, the one a touch is dispatched by, and asks each
target on the path, through the `PressProbe` its render view hands the store, whether a
recognizer there would contend for the press by the gate `RecognizerSet::dispatch` applies
before `add_pointer` (`GestureRecognizer::takes_down`, with the attachment's admission;
a detector's press members each carry an admission for the buttons their own slots act
on). So a control drawn
over, beside or around the field keeps its tap (a scrollbar's thumb, a tappable row),
while a scroll view's drag or an edge swipe, which claims only past its slop, a raw
listener that only observes the Down (a `RawTextField`'s padding focusing it), and a
detector whose recognizers refuse the touch (a secondary tap only) take no press from it;
it answers the part of itself the window shows
(`TextStoreRead::visible_bounds`) from the pipeline's placement query
(`PipelineOwner::presented_placement`: the paint walk's gates and composition, so an
offstage field shows nothing), which the platform draws inside; and its cursor-area loop
tells the observer when its box or its visible part moves (`TextStoreObserver::field_moved`),
apart from the layout change every caret move sends. The platform's edit menu reaches the
field as `EditCommand`s through its store (`TextStore::perform_edit_command`), performed by
the actions its chords invoke, under the same rules; Select picks the word at a collapsed
caret, the word before it past punctuation, never one past a line break, and is not offered
in an obscured field. The `text_editing` family pins this with
`a_field_leaves_its_selection_ui_to_a_platform_that_draws_it`,
`the_fields_own_handles_go_when_the_platform_takes_the_selection_ui`,
`a_control_over_the_field_keeps_its_press`, `a_button_of_a_chip_in_the_field_keeps_its_press`,
`a_scroll_view_around_the_field_leaves_the_handles_their_reach`,
`a_control_an_ancestor_draws_beside_the_field_keeps_its_press`,
`only_a_recognizer_that_would_take_the_press_keeps_it`,
`a_field_shows_only_what_its_ancestors_clip_leaves`,
`a_field_scrolled_inside_a_viewport_it_overflows_says_it_moved`,
`an_offstage_field_shows_nothing`,
`typing_moves_the_caret_and_only_a_moved_field_says_it_moved`,
`the_platforms_edit_menu_reaches_the_field_through_its_store` and
`an_obscured_field_offers_the_platform_no_copy_or_cut`.

### A field commits its composition before it loses its input

`EditableText` commits an active composition, keeping its text, through
`TextInputHandle::complete_composition` with its own token (ADR-0142 item 4):
on blur before the client detaches, on a pointer-down on the field before the
caret moves, and on a paste before the clipboard's text lands, so paste is
enabled during a composition while select-all still declines it. The commit
runs owner code (`on_changed`): the transition's later steps run in the same
`OwnerCalls` scope and its first failure is resumed after them. Tests:
`owner_code_is_contained_at_every_point`'s `editable: a blur during preedit …`
rows (push and pull) and
`a_pointer_down_and_a_paste_commit_the_composition_first`.

### `EditableText` answers an input method's pulls; one platform session is one change

**Choice:** `EditableText` is a `flui_platform::text::store::TextStore` (ADR-0090). The
input method reads the text, selection, composition and geometry in UTF-16
offsets and edits under a lock; a push `ImeEvent` is projected onto the same
store. A read-write session is written back to the controller once, at the
end of the grant: one listener notification and at most one `on_changed`,
however many edits the session made (a TSF conversion replaces, re-marks and
moves the caret in one session). The session's working copy is text; the
placeholders are settled at the write-back, where the edits that touch are one
`replace` of the value (`text/text_store/replaced.rs`), so an input method that
deletes a placeholder's character and writes it back under one lock keeps the
placeholder. Both run in the arbiter's `settle`, after the
lock is released, so `on_changed` may request a lock: `on_changed` first, then
the listeners. The write-back records what it owes, with the committed text
it produced, and `settle` takes every obligation before any owner code runs,
so a session that code opens settles its own after the owner heard of this
one, in commit order with each session's own text
(`a_listener_session_inside_settle_is_its_own_on_changed`). `on_changed` receives the
committed text (`TextEditingController::committed_text`, the composition left
out) and runs only when the committed value changed, a placeholder in another's
place included, so a session that only composes is no
owner change; a text form field reads its value the same way. Every call into
owner code, and every snapshot of it, goes through `OwnerCalls`
(`owner_code_is_contained_at_every_point`). The write-back
compares the controller's generation, in the same critical section, with the
one the session opened at, and the controller's identity: an application edit
or a swapped controller wins and the session is dropped. A panicking
`on_changed` is parked in the presentation's gate, after the observer heard of
the session, and resumed by the owner's next dispatch or anchor (ADR-0142 items 1–3). A lock asked for inside the frame
transaction (the whole frame drive, post-frame callbacks included, in the
harness's `tick` as in `flui-app`'s `UiRuntime::drive_frame`) runs after the
frame; a key press first runs those queued grants, so it lands after an IME
commit. **Tests:** `tests/text_store_kit.rs`
(`editable_text_conforms_to_kit_v1`,
`obscured_editable_text_conforms_to_kit_v1`; among the kit's cases,
`tsf_style_conversion_script` counts one owner notification for a whole
conversion session and `async_request_inside_a_transaction_waits_for_the_next_anchor`
defers a lock asked for inside the frame transaction to the next frame),
`tests/editable_text.rs`'s
`text_store::typing_after_a_deferred_commit_lands_after_the_commit`,
`text_store::on_changed_runs_after_the_lock_is_released` and
`text_store::an_app_edit_during_a_lock_is_not_overwritten`,
`text_store::swapping_the_controller_during_a_grant_drops_the_session` and
`text_store::a_panicking_on_changed_is_reported_once_and_the_field_keeps_working`, and `tests/form.rs`'s
`a_text_form_field_validates_and_saves_the_committed_text`. A lock
requested from a post-frame callback specifically: **Unasserted:** no test pins
this.

### Platform selection is exact; user selection snaps

**Choice:** a selection set through the text store
is kept at any scalar boundary, including inside a grapheme cluster (offset 4
of `"a😀e\u{301}…"` is between the `e` and its combining mark), because TSF and
AppKit address scalars and a snapped answer would disagree with what they set.
A tap, a drag and the arrow keys keep snapping to extended grapheme clusters
through the controller (its "Character unit"); a tap and a drag land where
`TextPainter::position_for_offset` answers, which snaps to an ICU4X
grapheme boundary while a caret query stays per scalar (flui-painting's
`ARCHITECTURE.md`, "Carets, selection and hit-testing read the layout that
measured"). The arrow keys step the same ICU4X graphemes a hit snaps to
("A ligature is one glyph and one caret stop per scalar" there), so an arrow key
lands only on offsets a hit can answer.
**Tests:** the kit's
`selection_inside_a_grapheme_is_kept_exactly`, for the platform half; for the
tap half, the painter's `a_combining_mark_is_one_hit_target` and
`a_zwj_family_is_one_hit_target` rows of flui-painting's `caret_contract`;
for the arrow keys, `the_editor_steps_the_graphemes_the_painter_snaps_to`.

### Text-store exact points use source scalar intervals in either direction

`TextStoreRead::index_at_point(Exact)` tests the interval between consecutive
source-scalar carets using its minimum and maximum x coordinate. An RTL pair
therefore names its source scalar rather than being treated as outside the text.
This retains the per-scalar caret contract; it does not introduce a visual-run
hit topology for discontinuous mixed-bidi ranges. `Nearest` remains a boundary
query. **Test:** `rtl_scalar_rect_midpoints_resolve_to_the_source_scalar`.

### Selection dragging belongs to the mounted field and its contact

`EditableText` retains the source anchor and typed contact in its state. A
same-controller configuration rebuild preserves that drag; only the first active
contact can move or terminate it. Disablement, actual controller replacement and
disposal retire it. Double-tap word selection deliberately takes over and clears
ordinary drag tracking. Admission precedes focus callbacks; a callback that
retires the contact prevents the subsequent caret write.
**Tests:** `selection_drag_survives_a_same_controller_rebuild`,
`foreign_release_preserves_the_selection_contact`,
`foreign_cancel_preserves_the_selection_contact`,
`disabling_the_field_retires_its_selection_contact`,
`replacing_the_controller_retires_the_old_selection_contact`.

### Non-IME splices collapse after the resulting grapheme

`TextEditingController::insert_str` moves its collapsed caret forward to the
next ICU extended-grapheme boundary of the resulting document. Inserted bytes
can join a following combining mark, and deleting a selected separator can join
regional indicators; neither leaves Backspace starting inside the new cluster.
Raw text-store/IME scalar selection remains exact under ADR-0090.
**Tests:** `insertion_keeps_the_caret_after_the_joined_combining_cluster`,
`deleting_a_separator_keeps_the_caret_after_the_joined_flag`.

### Word and grapheme movement use ICU4X, with the dictionaries the application brings

**Rule:** one Unicode source (ADR-0416 §6): graphemes and words are segmented
by ICU4X, the data Parley shapes with, and no second segmenter is a dependency.

**Choice:** the controller's grapheme steps (arrow keys, Backspace, Delete,
the selection setters' snap) and keyboard word jumps walk the boundaries in
`flui_painting::text_boundaries`: ICU4X's grapheme segmenter and its word
segmenter with the dictionaries of the build, the data Parley already brings and clusters
the painted text by (ADR-0416 §6). The obscuring mask and the text store's
obscured ranges count the same clusters. Double-tap word selection
(`TextPainter::word_boundary`; flui-painting's `ARCHITECTURE.md`, "Carets,
selection and hit-testing read the layout that measured") picks
from the same word segments with its own tie-break. So a caret an arrow key
places is one a tap can place, and a Backspace removes what was drawn as one
character. `flui-widgets` has no `unicode-segmentation` dependency, and
`deny.toml` bans it except for the third-party crates that bring it.

A query segments from the start of the line that holds its offset (a break
after LF is mandatory for graphemes and words), so a step costs the length of
its line, not of the buffer; the backward word jump walks forward one line at
a time and allocates nothing.

**Words of scripts without spaces.** Thai, Lao, Khmer and Burmese, and apart from them Chinese and
Japanese, have words no rule of UAX #29 finds. Their dictionaries are megabytes, so an application brings
them with the features `southeast-asian-words` and `chinese-japanese-words` of `flui`
([ADR-0627](../../docs/adr/ADR-0627-the-words-of-a-script-without-spaces-are-told-by-dictionaries-a-feature-brings.md)).
Every other script works without.

**Tests:** `the_editor_steps_the_graphemes_the_painter_snaps_to`
(`tests/editable_text.rs`, the `text_editing` table) steps the arrow keys and
Backspace through a ZWJ family, two flags, stacked combining marks, CR LF and
the conjunct "क्षि", and compares the stops with
`flui_painting::text_boundaries::graphemes`. The row pins the shared contract; the
`deny.toml` ban on `unicode-segmentation` is what fails if a second segmenter
returns.

**Consequences, named rather than left to be discovered:**

- **Without its feature a character of such a script is a word**: a word jump and a double tap take one
  character with its marks (WB999). flui-painting's
  `a_dictionary_tells_the_words_of_a_script_without_spaces` and
  `without_a_dictionary_each_character_is_a_word` pin both sides.
- **Every other script named here — Arabic (clusters-only, see the caveat
  below), Latin with apostrophes, emoji clusters — segments correctly** per
  UAX #29's own rules, which is the ceiling this crate claims for them; no
  claim is made about Hebrew.
- **Grapheme-cluster correctness is unaffected.** The dictionary gap is
  specific to WORD boundaries; cluster boundaries (caret, Backspace,
  Delete) come from ICU4X's grapheme segmenter, a different UAX #29 mode
  with no dictionary dependency, and are correct for
  every script including all the ones named above.
- **The word-jump modifier follows the tree's `PlatformConvention`.**
  `is_word_jump_modifier` takes the platform the field or area read from
  `PlatformConvention::of` at its last build, which the runtime installs
  from the platform its runner names. `word_jump_modifier` stays a pure
  `(platform) -> Modifiers` table. A `wasm32` build is named `Unknown`
  (Control jumps by word) until the web runner reports the browser's OS
  ([gaps](../../docs/gaps.md)).

**Boundary tests:**
`two_space_run_word_boundary`, a row of flui-painting's `caret_contract`
(`crates/flui-painting/tests/caret_contract.rs`), pins a specific boundary rather than a loose "some boundary was found" check:
`"foo  bar"` at 3/4/5, where an offset inside the two-space run selects the
whole run. The controller's word-jump stops (skipping trailing whitespace, a
whitespace run as one stop, an apostrophe inside a word, the CJK per-character
split), the word-jump modifier's platform table, and the rest of the
`word_boundary` tie-break matrices (`"foo bar"` at 0/3/4/7; `"(foo"` at 1;
`"日本語"` at 3; `"foo, bar"` at 3/4; leading/trailing whitespace at a buffer's
own edges; ZWJ emoji clusters): **Unasserted:** no test pins this. For Arabic
the claim is only that a word jump never lands inside a char and always makes
progress, not any cluster-vs-word segmentation for that script.

### `GestureDetector` composes AROUND `Listener`, not inside it, for double-tap word selection

**Rule:** reuse tested framework machinery
(`flui_interaction::gesture::DoubleTapGestureRecognizer` via
`flui_widgets::GestureDetector`) rather than hand-rolling tap-count/slop/
timeout tracking a second time inside `EditableText`'s own pointer
handlers.

**Choice:** `EditableTextState::wrap_double_tap_word_select` composes the
generic `flui_widgets::GestureDetector` as the OUTER parent of
`install_pointer_handlers`'s `Listener`-based field, not the reverse.
`Listener` acts before the arena decides, so plain tap-to-place-caret and
drag-to-select are unaffected by the double-tap
recognizer's presence next to them. `GestureDetector`'s
`DoubleTapGestureRecognizer` watches the SAME pointer stream in parallel
(both layers use `HitTestBehavior::Opaque`, so both receive every
contact) and its `on_double_tap_down` callback widens the caret `Listener`
just placed into the enclosing word through
`RenderEditable::word_range_at_local_offset`, which asks
its painter's `word_boundary` (see "Word and grapheme movement use ICU4X, with the
dictionaries the application brings"). That is ICU4X word segmentation over the
same segments Ctrl/Alt+Arrow word-jump walks, and NOT the same function: the
keyboard path's `next_word_start`/`previous_word_start`
(`flui_painting::text_boundaries`, the stops a field also publishes) answer a directional
"next/previous stop" query with their own asymmetric tie-break, while
`word_boundary` answers "which segment is under this exact
position" with a different one. A double-tap and a keyboard word-jump can
therefore disagree at the exact boundary between two segments; they are not
unified behind one primitive.
The same callback makes the contact go on by word: what the drag selected stays selected
and grows word by word (`PressUnit`). A finger goes on as a long press of the word does, under
the magnifier, once it has left the reach of a tap. The clicks after the second are counted in the field
(`PressRun`), from the one this callback found and by the rule `TapAndDragGestureRecognizer`
counts by, `GestureSettings::continues_taps`: a third selects a paragraph, or a line on
Linux, and so on by platform (`PressUnit::of`).

**Why the field counts on.** A press places its caret at once, though an ancestor holds the
arena, so it goes through `Listener`; `TapAndDragGestureRecognizer` tells of a press only
when it has won.

**Whose contact a drag is.** `SelectionClaim`, a recognizer on the same `Listener`, joins the
arena for the field's contact and accepts it once it leaves a tap's reach while it selects
(`SelectionDrag::takes_its_contact`): a mouse or a pen that drags, a finger that drags on from
a double tap. A page that scrolls or a `SelectionArea` around the field then lose it. The
double-tap recognizer cannot do that, since it gives up a contact that moves so far. A finger
that has not tapped twice claims nothing, so it scrolls the page or the field. A second tap that
rests until it is a long press goes on as that long press: on iOS it moves the caret.

**Consequences, named rather than left to be discovered:**

- **`on_double_tap` itself is deliberately left unset** on this detector
  — word selection only needs the earlier `on_double_tap_down` signal, not
  confirmation that the second contact also lifted cleanly.
- **`on_double_tap_down` alone mounts the double-tap recognizer.** The
  detector's press group counts either double-tap callback as the double
  tap's presence, so a detector configured with only `on_double_tap_down`
  joins the arena and its callback fires.

**Tests:**
`a_double_tap_selects_the_word_under_it` (`tests/editable_text.rs`)
is the end-to-end proof that a double-tap on a mounted `EditableText` actually
selects the word, not just that the underlying callback fires. It also pins the
DOWN-not-UP timing, since it asserts the word selection on the second contact's
DOWN before that contact lifts, and that a detector with `on_double_tap_down` and
no `on_double_tap` joins the arena.

### `EditableText::on_changed` reports only the user's edits, and a text form field reads its controller

Platform accessibility Focus and SetValue requests use the current field's
lifecycle-acquired writer, controller and exact generation-checked focus
attachment. SetValue reports a user edit through the same observer as keyboard
input and drains accepted IME grants first. Delivery revalidates ownership after
that drain because callbacks may adopt the node into a later attachment. An
enabled but unfocusable document remains writable; Focus separately checks
eligibility and is advertised only while eligible. Disposal withdraws authority
before cleanup, so queued work cannot edit or detach a later owner.

The `native_actions` rows in `tests/editable_text.rs`, registered in
`text_editing`, exercise queued Focus and SetValue through the headless host,
current controller replacement, Unicode and empty edits, disabled and retired
targets, deferred grant ordering and same-parent attachment takeover before and
during delivery. These are producer and UI runtime-routing contracts; native UIA
TextPattern, selection, password handling and screen-reader execution require
separate verification.

**Choice:** controller listeners are `Send + Sync` and cannot reach
owner-thread form state, so a text form field takes the user's edits from
`EditableText::on_changed` (typing, deletion, IME commit, cut, paste — not
`set_text`, and not the edit an `on_submitted` callback makes), and reads the
controller's text before it validates or saves. A caller's own controller
edit is therefore validated and saved but does not mark the field interacted,
and a reset's write-back needs no equality guard. Because the controller is
the value, `FormFieldHandle::set_value` on a text form field writes the text
into the controller too, so the field's value and its controller never
disagree. **Tests:**
`reset_restores_initial_values_and_clears_errors_and_interaction` (the reset's
write-back does not mark the field interacted). `on_changed` reporting the user's
edits but not the caller's own, and `set_value` on a text form field seen by
`value`, `validate` and `save`: **Unasserted:** no test pins this.

### A paragraph's links are focus stops of their own

**Choice:** `Text::on_link` makes a `LinkedText`, which lays its `Text` in a `Stack`
(constraints passed through) beside one zero-size focus stop per link; a text without
links stays one element. Each stop hosts a node whose rect is the
link's glyph bounds from the committed layout, kept within the paragraph's box
(`RenderParagraph::link_bounds`; a last line's box can end a
rounding error past the paragraph) and whose reading place is before the inline child that follows
it (ADR-0575). Tab therefore reaches links in reading order among every other control, at any
text scale, and the reveal on focus scrolls the link, not the paragraph, into view.

A link is one link across rebuilds by what it links to and which occurrence of that target
it is, not by its place in the text. Its slot keeps the tap recognizer, the focus node, the
lane registrations and a `TextLinkKey` for its accessible node, and its stop is keyed by
that slot. So a link added or removed before the focused one leaves the focus, a press in
flight and the node with their link.

Enter and Select open the focused link through a `Shortcuts` around the paragraph that binds
them to `ActivateLinkIntent` (ADR-0079, amendment for links). The link declares
`ActivateIntent` and `ActivationPressIntent` disabled, because the default bindings send
`ActivateIntent` for Space's release too: Space neither opens a link nor activates a control
around it, and keeps bubbling.

While the focus is visible the paragraph draws the `FocusRingStyle` bands just outside each
line of the link's glyphs, so a wrapped link gets a ring per line and the letters stay
uncovered. The link nodes are focusable and focused with the link, and their `Focus` action
requests assistive focus; the stops publish no semantics of their own. A link of which no
glyph is shown takes no focus, whether `max_lines`, an ellipsis or the edge of a clipped
paragraph hides it: after each layout that changes it, the
paragraph tells a `ShownLinksListener` which links show one, the `LinkedText`'s state
keeps the answer in each link's slot, and rebuilds the stops when one changed.

**Why:** one paragraph stop roving between its links would need to re-run outer traversal
at its first and last link (resolution stops at the nearest `Actions`) and map entry
direction and assistive focus by hand; a real node per link gets traversal groups,
directional focus, reveal and modality from the focus system. Nesting one `Focus` per link
around the paragraph would tie each `Focus` element to a place in the text, so a link added
before the focused one would move the focused node to another element. **Tests:**
`tab_stops_on_each_link_and_enter_opens_it`, `a_focused_link_rings_each_line_of_its_glyphs`,
`assistive_technology_focuses_a_link`, `tab_to_a_link_below_the_view_scrolls_it_into_view`,
`a_shadowed_link_takes_no_stop_and_a_textless_label_is_still_read`,
`select_opens_a_link_and_space_activates_nothing_around_it`,
`a_link_the_layout_cut_takes_no_focus`, `a_link_is_a_stop_while_the_layout_shows_it`,
`links_keep_their_focus_when_links_before_them_change`,
`a_press_spanning_a_rebuild_opens_the_link_it_began_on`,
`unmounting_a_linked_paragraph_releases_its_links`.

### What a selection area shows of a text, and what its selection covers of it, are derived

A `SelectionArea` holds one selection, two ends that name a text and a byte, and the texts beneath
it, a text inside a widget of another text among them (ADR-0452 §6). All else is derived from those
and from the render tree, by one module for each question:

- **What is shown, and where** (`text/selection_area/shown.rs`). The area's content shows a text
  where no render object above it, up to that content and with it, leaves its subtree out of
  semantics or has a paint that panicked, and each shows the
  child the text is in (`PipelineOwner::presents_to_semantics`), and a text whose words are silenced
  is not shown (`RenderParagraph::is_document_text`), so a widget that an ellipsis hides
  takes its texts with it under a `RichText` as under a `Text`, with semantics on or off. While
  semantics is on the last publication answers, whose walk asks each render object the same and
  leaves out more: what the last layout did not place, what a clip leaves nothing of and what a
  later sibling blocks. The place of a text is its lines within the clip of each paragraph around it.
- **The order** (`order.rs`). The texts of the area's own stand in reading order, and each nested one
  after its host at the byte of its placeholder. A nested text that is not shown keeps its place, so
  an end of the selection in it is a place of its host, and is in no copy, under no pointer and
  stepped into by no key: the texts in its own widgets stand, for the keys and the copy, in the
  placeholder of the nearest text around it that is shown. A text of the area's own that is not shown
  has no place, and while it holds
  an end each text keeps the part it has.
- **The covered part of a text** (`covered_part.rs`), which its paragraph highlights. The entry of a
  text keeps what bounds the part, not bytes alone: the text's own edge, the byte an end stands at,
  or the place beside the nested text that holds the end. The bytes are derived again in the build
  that rewords the text or moves the nested one, before the paragraph reads them. After a frame
  that let a text in, moved one, reworded one with widgets or one that has a part or, by a layout, put two in another
  order, the parts are given anew from the
  order of that frame.

A change that is one of these adds its case to the module that owns the question. A test for "is it
hidden" in the pointer, the copy or a key, or a byte range kept beside the part, is a second owner.

**Tests:** `selection_model.rs`, `selection_area_nested.rs`, `selection_area_input.rs`,
`selection_area_handles.rs`, `selection_area_controller.rs` and `selection_area.rs`.

## Forms

### A form field validates at the event, not in `build`

**Choice:** `build(&self)` cannot mutate, so the autovalidate switch runs at the
moments that would schedule a build: `did_change` (a user edit),
`init_state` (mount), `did_update_view` (reconfiguration), a field joining an
`Always` form, the field's focus wrapper losing focus, and the form's
`validate()`/`reset()`. A parent's rebuild updates the form before its fields, so the
form's pass still asks the old validators, and each field asks again under the form's
mode once it holds its new configuration. A field whose shown error changed schedules its own
rebuild through the `RebuildHandle` it took in `init_state`. A form `reset()`
defers the form-level autovalidation to the end of its loop, so it runs once
after `reset`. A field is always wrapped in its unfocus
`Focus` (not focusable, so
never a traversal stop, and no semantics) and checks the modes at focus loss, so a
mode change never remounts the field's content. Tab order between form fields
and `OnUnfocus` validating as Tab leaves a field: **Unasserted:** no test pins
this.

**Tests** (`tests/form.rs`): `validate_shows_the_validator_error_and_revalidating_a_valid_value_clears_it`,
`reset_restores_initial_values_and_clears_errors_and_interaction` (an edit
after a reset validates again under `OnUserInteraction`),
`a_reconfigured_field_is_validated_by_its_forms_mode`. Most frames are driven with
`tick`, which does not dirty the root, so a field that stored its error
without scheduling a rebuild fails the first one. The remaining autovalidate
modes — `OnUserInteraction` validating only after the first edit, the same
mode set on the form validating every field after any edit,
`OnUserInteractionIfError`, and `Always` at mount and on every change:
**Unasserted:** no test pins this.

### A form submitted with errors takes the focus to the first

**Choice:** `FormHandle::submit` validates, saves when every field passes, and otherwise focuses
the first node Tab visits in a field that has an error. The order is the traversal scope's, not the
one the fields joined the form in, so a field added later above the others comes first, and a field
nothing can focus is passed over. The focus brings the field into view, and a screen reader reads the
field it comes to with its error, which is the hint of the input;
the error line, a live region, says nothing when the same error
stands. Flutter's `FormState.validate` announces the first error and leaves the focus on the button.
**Tests:** `a_form_submitted_with_errors_takes_the_focus_to_the_first`,
`the_first_error_is_the_one_tab_visits_first`.

### A form is driven through `FormHandle` and `FormFieldHandle`, not a key

The event methods `FormHandle::save`/`reset` and
`FormFieldHandle::did_change`/`reset` forward the caller's `EventContext` to their
callbacks (ADR-0086). Validators remain queries with no writer. Form reset
restores its validation-suppression flag on unwind, so a panicking user callback
cannot disable validation for later edits; the partial field mutations are not
rolled back. A field schedules its rebuild immediately after committing its
reset state, before the controller sink and `on_reset`, so an unwind cannot hide
that partial commit behind stale UI. `a_panicking_reset_callback_does_not_disable_later_form_validation`
pins recovery and visibility. Context forwarding: **Unasserted:** no test pins
this.

**Choice:** The caller creates a `FormHandle`/`FormFieldHandle` and passes it
to the widget (`Form::handle`, `FormField::handle`), or reads `Form::of`. A
handle is a cheap `Rc` clone that owns the state, so it outlives the build
that created it and needs no key registry. A mounted field rebuilt with a
different handle moves onto it: the new handle takes the field's value,
error, interaction and registration slot, and the old handle is detached.
Each mounted form or field holds an exclusive generation-stamped attachment
lease. A simultaneous duplicate is reported and isolated behind a fresh
internal handle before configuration mutates the requested handle; conditional
lease cleanup prevents a refused or stale owner from detaching the live one.
Acquiring a replacement precedes releasing the current lease, so a busy target
cannot leave a mounted state detached. This is a local recovery contract rather
than a panic because duplicate attachment is caller-triggerable and lifecycle
admission is infallible. The tracing error is paired with the typed
`take_attachment_error` drain on the requested handle, matching the framework's
duplicate-`GlobalKey` diagnostic shape instead of making a mount-time error look
like an event-time `Result`.
A handle is not the element's identity, so a field rebuilt with a different
handle keeps its element and state. A text form field rebuilt without the
caller's controller moves its text into a controller it owns.
**Tests:** every `tests/form.rs` case drives the form through a handle;
`a_form_handle_refuses_a_second_simultaneous_mount_before_mutating_the_first`.
A new handle on rebuild taking the mounted field over, a dropped caller's
controller moving its text into a field-owned one, the same duplicate-mount
refusal for a `FormFieldHandle`, a rebind onto a busy handle, and unmounting a
text form field releasing its callbacks and controller binding:
**Unasserted:** no test pins this.

### A field registers with its form in lifecycle hooks

**Choice:** `init_state` registers, `did_change_dependencies` moves the
registration when the enclosing form changed, and `dispose` unregisters.
Registration order is kept; the
form holds each field strongly and each field holds the form weakly, so a
`FormHandle` captured in a field callback is a cycle only until that field's
`dispose`. **Unasserted:** no test pins this.

### A text field's error line is a live region instead of an announcement

**Choice:** `validate()` makes no announcement; `RawTextFormField`'s error line
is a `Semantics` container with `live_region(LiveSetting::Polite)`, which
assistive technology reads when it appears. **Unasserted:** no test pins this.

### `Form` carries the form semantics role

**Choice:** `Form` is a semantics container with `SemanticsRole::Form`
(AccessKit `Role::Form`), so a screen reader can name the group.
**Tests:** `a_covered_retained_form_stays_absent_after_a_late_controller_update`
(`tests/semantics.rs`) finds the published `Role::Form` node.

### `RawTextField` and `RawTextFormField`, not `TextField` and `TextFormField`

**Choice:** the theme-free text field and form field are named `RawTextField`
and `RawTextFormField` so that, with the `material` feature on,
`flui::prelude::TextField` and `flui::prelude::TextFormField` mean exactly the
Material types (`flui_material::TextField`, `flui_material::TextFormField`):
enabling a feature never changes what an existing name resolves to.

## Scrolling

### Scroll views scroll themselves

`ListView`, `GridView`, `CustomScrollView`, `SingleChildScrollView`, `AnimatedList` and
`AnimatedGrid` each hold one `ScrollViewConfig` and implement `ScrollView`, whose provided methods
are the scroll builders; a scroll widget a package writes does the same. Each builds a
`Scrollable` over a passive viewport: `Scrollable::new` takes the closure that builds the viewport
from its shared `ScrollPosition`, and `Viewport::new` takes that position, so the gestures, the
controller and the viewport's committed extents meet in one position. A viewport never owns an
offset of its own; one that never moves is given `ScrollPosition::fixed`. The axis direction is
resolved once from the configured axis, `reverse` and the ambient `Directionality`, and the
scrollable orients its gestures by the same value. `standard_scroll_views_scroll_themselves`
drags and wheels each of them, forward and reversed, with no `Scrollable` of the caller's.

`SingleChildScrollView` is as large as its child, as far as its parent allows, on both axes: its
viewport is `RenderSingleChildViewport`, which measures the one box before it sizes itself
([a viewport over one box takes the box's size](../flui-objects/ARCHITECTURE.md#a-viewport-over-one-box-takes-the-boxs-size)).
So it is a row of a `ListView`, whose rows are measured with no bound along the list, or a child of a
`Column`, with no `SizedBox` around it. The views over slivers fill a bounded parent and refuse an
unbounded cross axis; `shrink_wrap` lifts the bound on their main axis alone.

### A scroll view asks its `ScrollBehavior` what its configuration leaves open

`ScrollViewConfig` holds only what the author said: `physics` and `devices` are `None` until a
builder sets them. `Scrollable` resolves each open setting by asking the `ScrollBehavior` of the
nearest `ScrollConfiguration`, or `DefaultScrollBehavior` where there is none, with a
`ScrollBehaviorDetails` of the `PlatformConvention` it is built under and its axis. The default
behavior answers `BouncingScrollPhysics` on macOS and iOS, `ClampingScrollPhysics` elsewhere, and
every pointer kind but the mouse for drags: the mouse scrolls by its wheel and the scrollbar and
leaves a drag to selection (`the_default_scroll_behavior_leaves_a_mouse_drag_to_selection`). A
widget with a drag of its own, an `AnchoredDrag` (a sheet, a swipe row), names every device on
its scrollable. A `ScrollConfiguration` notifies its dependents only when its
behavior is another `Rc`, and a scrollable keeps the physics it was answered until the behavior,
the platform or the axis changes, so a rebuild keeps one physics and its owner
(`a_scroll_view_asks_its_behavior_again_only_when_it_changes`). What the view names wins over the
behavior (`a_scroll_configuration_answers_what_a_scroll_view_leaves_open`).

Whether a release flings is the drag gesture's question: `DragEndDetails::fling_velocity` is zero
below `GestureSettings::min_fling_velocity`, and the standard physics fling on any other finite
velocity, with no threshold of their own. Their coefficients are private and checked by
`try_new`, which refuses a value outside the open range `(0, 1)` with `ScrollPhysicsError`.

### Programmatic scroll replacement preserves the published velocity

`ScrollController::animate_to` services its command through the existing owning
scroll driver and `AnimationController::retarget`. A controller already tracking
the pixel position keeps its sample, velocity and frame origin; only an external
position write requires synchronization. A target equal to the current position
short-circuits only at rest. While moving, the driver brakes continuously and
then settles exactly at that target. Scroll and page controllers accept the same
`SharedCurve` handle used by `MotionSpec`.

`scrollable_retarget_preserves_the_position_velocity` and
`scrollable_retarget_at_the_current_position_brakes_continuously` compare mounted
pixel-position intervals across replacement, then assert the exact final
position and ended scrolling activity.

### Scroll resistance and controller attachment ownership

`BouncingScrollPhysics` resists additional outward displacement from the current
overscrolled position, or from the boundary when first crossing it. It does not
reapply resistance to accumulated overscroll: zero input preserves the position,
and movement toward the valid range is unrestricted. Crossing the whole range
uses the newly crossed edge. The resistance stiffens with the overscroll: each outward
pixel moves the content by `coefficient · (1 − overscroll / viewport)²`, integrated over
the pull, so the overscroll nears the viewport's length and never reaches it, and a pull
split over many events lands where one event would. Public rows `bouncing_lower_edge_preserves_outward_direction`,
`bouncing_upper_edge_preserves_outward_direction`,
`bouncing_stationary_input_preserves_overscroll`,
`bouncing_inward_motion_and_crossing_respect_the_new_edge` and
`bouncing_resistance_stiffens_toward_the_viewport_length` pin these decisions in
`scroll_physics_and_activity`.

Extents are validated where they enter: `ScrollController::update_dimensions` refuses
values that are not finite, a negative viewport or `min > max` with `InvalidExtents`, and
`ScrollPosition` refuses unordered or NaN content extents from layout, keeping the
committed range. Physics handed such metrics directly clamp nothing
(`unordered_extents_are_refused_and_bound_nothing`).

Changing a `Scrollable` controller's position identity stops the old trajectory
before changing its value/status listeners, then detaches the old command
listener and cancellation hook. A stopped trajectory cannot transfer its old
metrics to the new position. Rebuilding with the same identity preserves the
run. A `Scrollable` built without a controller uses one its state makes and keeps
for as long as it is mounted, so a parent rebuilt mid-drag (a `LayoutBuilder`, a
focus change above it) changes no identity: the offset, the owner and the drag
survive (`a_same_position_scrollable_rebuild_preserves_motion`). Cancellation hooks have an owning attachment: detaching or disposing an
older attachment removes its hook and pending command only if that hook is
still installed. Hook comparison/take is under a short owner-local borrow; retired hooks,
command values and animation callbacks retire or execute after it is released.
This does not introduce multi-position commands or arbitration between several
scrollables driving one position. The public rows
`a_scrollable_swap_stops_old_motion_and_retires_its_jump_hook`,
`a_same_position_scrollable_rebuild_preserves_motion` and
`retiring_one_scrollable_preserves_a_later_owners_jump_hook` exercise virtual
frames, retired-controller commands and a shared-controller detach.

Pending commands and cancellation hooks use owner-local cells. Replacement
extracts the outgoing command before user destruction. A jump publishes pixels
before that destruction, preserving a newer reentrant jump or animation. Queued
animation replacement retires the displaced curve before notifying the latest
command. Both notification channels and outgoing ownership share ADR-0178's
first-failure custody. `replacing_pending_scroll_motion_delivers_and_recovers_after_user_failure`
checks individual and competing failures, self-removing observer retirement and
subsequent mounted motion. `retiring_scroll_curves_preserves_newer_reentrant_commands`
checks pending and active curves with both command kinds through actual
Scrollable frames. Each admission has a live pointer identity that remains
after its command is serviced. A jump commits before invoking its stop hook
and publishes pixels only while still current, so callback reentry can
supersede it without stale writes. The public row
`stopping_scroll_motion_preserves_commands_admitted_by_activity_observers`
checks commands admitted by actual mounted cancellation callbacks.

An actual position change in `Scrollable` also replaces the private detector
ownership identity. Incoming recognizers and mounted weak targets commit before
outgoing contact cancellation; the old Move or terminal cannot drive the
replacement position. Ordinary same-position rebuild retains the contact.
`replacing_a_scroll_position_cancels_its_contact_and_recovers` checks Up/Cancel
and fresh-contact recovery.

The gesture inertia drivers in `Scrollable` and `InteractiveViewer` depend on the ambient `VsyncScope` during lifecycle hooks.
Same registry identity preserves motion. `Scrollable` transfers an accepted
trajectory between live registries without cancelling it. Losing its clock stops
at the sampled position before rebinding, preventing unbound settlement from
jumping the scroll position. Viewer clock replacement retires its old
trajectory before rebinding its `DrivenController` owner.
Admitted contacts keep their gesture profile. The public row
`replacing_vsync_releases_old_seats_and_drives_fresh_contacts` observes retired
clock immobility and fresh motion on the new clock. Viewer stops at a boundary
only when containment refuses proposed displacement; a repeated accepted frame
sample preserves the trajectory. `a_repeated_frame_does_not_cancel_viewer_inertia`
checks zero elapsed time followed by real progression and recovery.

`an_active_fling_migrates_between_registries` checks continuity, new-clock
progression and withdrawal during an active fling.
`a_notched_wheel_run_migrates_with_its_accepted_destination` additionally verifies
that the next wheel packet accumulates against the retained goal. The size row
`an_active_size_run_migrates_between_registries` observes actual layout width;
`switching_entries_migrate_their_incoming_and_outgoing_runs` observes both painted
fade factors and outgoing-child retirement. The Dismissible rows
`a_returning_dismissible_migrates_between_registries` and
`a_collapsing_dismissible_migrates_between_registries` measure painted return
coordinates on both axes and collapse height, including completion exactly once.

Viewer focal inertia requires a live bound driver. Without one, release retains
the current scene transform and still reports the measured interaction velocity;
it does not submit an unbound simulation that would settle synchronously.
Clock replacement withdraws release authority before stopping and rebinding,
then publishes the driver's actual binding state for retained callbacks.
`viewer_focal_fling_advances_then_stops_on_new_input` covers initial detachment,
detachment during coast, frame-work drainage and fresh motion after reattachment.

### Wheel precision and the snap policy select what a packet does

A scrollable whose snap policy counts in targets (`SnapPolicy::step` answers) reads a packet as
steps or as pixels, by its unit and precision (`wheel_steps`, `scroll/item_step.rs`):

| Packet | Under a policy that steps | Under any other |
|---|---|---|
| `Detents` | that many targets, the parts of one carried (`CarriedDetents`) | pixels, by the row of its precision below |
| `Notched`, in `Lines` or `Pixels` | one target, by the sign | eased over 150 ms |
| anything else | at once, then the settle of a quiet stream | `Notched` eased over 150 ms, the rest at once |

A step eases over the same 150 ms. An immediate packet stops the previous synthetic trajectory
once. Repeated accepted ticks add to the committed outstanding destination, then animate from the
displayed pixels; restarting does not discard unfinished distance. Accepted motion identity is
committed before activity callbacks, so reentry cannot let an older handler overwrite newer work. A
current drag, controller replacement or unmount retires that owner's motion. Independent
presentations use their own clock and state.

Every move counted in targets, a notch, an arrow key or an assistive step, starts from one base
(`ScrollOwner::step_base`): the target of a notch's run while that run is live, else what is shown.
What is carried of a detent is dropped by a reversal, another device or latch, and a base that
moved. At the end of the range the packet is left to the enclosing scrollable. The policy is asked
before the target of a notch or the sequence changes, so one that panics or answers an offset that is not finite
moves nothing.

This is an authored local default. There is no wired `SystemPreferences` or
duration-scale producer supplying this scroll policy. Ambient vsync remains
required for animated progress. Public rows
`notched_wheel_accumulates_distance_and_eases_out_in_150ms`,
`precise_and_unknown_wheels_interrupt_synthetic_motion_once`,
`replacing_or_unmounting_a_scrollable_retires_its_notched_motion` and
`dragging_interrupts_notched_motion_and_windows_progress_independently` pin
distance, interruption, retirement and independent-clock behavior;
`a_wheel_packet_steps_or_scrolls_by_its_unit_and_precision`,
`a_high_resolution_wheel_steps_once_per_whole_detent`,
`a_step_counts_from_the_notches_target_and_else_from_the_item_shown` and
`a_scrollable_whose_policy_has_no_step_scrolls_a_notch_as_before` pin the steps.

Win32 packet distance alone does not establish a device's physical notch
capability. Microsoft documents smaller-than-120 wheel messages for finer
resolution in [WM_MOUSEWHEEL](https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-mousewheel).
The native adapter marks observed nonzero fractional wheel units `Precise`;
integral and zero packets remain `Unknown`. Known backend classification can
produce `Notched`, including the line-step wheel deltas a host reports. The platform contract row
`fractional_native_wheel_packets_preserve_observed_precision_and_source` drives
actual queued messages through an owned hidden HWND, preserving source metadata
and signed units with fractional packets and an integral unknown control.

### Remaining touch contacts retain scroll drag ownership

`Scrollable` explicitly selects `DragPointerStrategy::ContinueWithRemaining`
on its `GestureDetector`'s drag slot. Lifting the current touch while another
admitted touch remains rebaselines the drag rather than emitting an intermediate
release or fling. The final release uses that surviving contact's measured
motion. Other `GestureDetector` consumers keep their selected policy. The public
row `a_remaining_touch_continues_scroll_without_an_intermediate_fling` observes
continued pixels before final release and subsequent ballistic progress.

### Terminal inertia uses admitted gesture policy

`Scrollable` and `Dismissible` consume the admitted terminal
impulse from `DragEndDetails::fling_velocity()` (ADR-0172). Axis selection and
scroll reversal preserve its sign. The recognizer applies the contact's captured
minimum and maximum before release; these consumers do not replace that policy
with a framework default. Scroll physics and dismissal direction/threshold
rules remain independently authored. Raw measured velocity remains available to
application callbacks.

`terminal_scroll_motion_uses_the_admitted_fling_profile` observes bounded coast,
below-minimum rest and fresh-contact recovery after a live profile change.
They also admit a maximum above the framework baseline and observe the larger
coasting distance; no second default ceiling constrains the resolved impulse.
`dismissal_release_uses_its_captured_fling_profile` and
`vertical_dismissal_release_uses_its_captured_fling_profile` preserve dismissal
thresholds and the active contact's impulse on both axes.

`InteractiveViewer` seeds focal friction from
`ScaleEndDetails::focal_fling_velocity()`. Contact Down and native Begin capture
the release policy; replacing the source before End affects the next sequence.
Its public interaction callback retains the raw focal measurement in logical
pixels per second and the separate dimensionless scale velocity.
`viewer_touch_focal_inertia_uses_the_admitted_profile` and
`viewer_native_focal_inertia_uses_the_admitted_profile` observe below-minimum
rest, the captured maximum and fresh-sequence recovery through actual frame
motion.

### Accepted gesture cancellation does not commit a release action

Accepted drag cancellation still reaches `on_end`, carrying
`GestureEndReason::Cancelled`; normal release carries `Completed` (ADR-0112).
Pre-acceptance rejection remains `on_cancel`. Recognizers clear their contact
before either terminal callback and invoke it without a state lock.
`horizontal_drag_pointer_cancel_after_acceptance_ends_and_does_not_wedge_the_detector`
observes both reasons and a subsequent contact.

`Scrollable` excludes measured velocity on cancellation. In-range cancellation
ends activity and resets direction to idle; overscroll uses zero-impulse physics
recovery, with the existing ambient-vsync requirement. Public rows
`cancelling_an_in_range_scroll_ends_activity_without_coasting` and
`cancelling_bouncing_overscroll_settles_without_release_velocity` advance virtual
frames and then perform a new gesture.

`Dismissible` returns a cancelled drag to its original location, including a
drag at its full extent: the return replaces the settle the cancellation started,
and a rest out is acted on only after the frame, when the return already moved
the card. It applies no dismissal threshold or release velocity. Public horizontal
and vertical rows `a_cancelled_horizontal_dismiss_restores_the_card` and
`a_cancelled_vertical_dismiss_restores_the_card` check no dismissal, restored
hit location and the next completed dismissal in `animation_and_visibility`.
The row `cancelling_a_fully_slid_card_restores_it_without_dismissal` covers the
completed-bound bypass through an actual out-of-bounds pointer move.
A cancelled back swipe restores the still-current route regardless of its
position or velocity; a route already navigated away retains the existing
active-route settling policy. The public PageRoute row
`cancelling_a_back_swipe_past_halfway_keeps_the_route` checks the route, gesture
counter and next completed swipe.

`InteractiveViewer` clears pan bookkeeping and forwards the reason to
`InteractionEndDetails`. Discrete wheel and panzoom updates synthesize
`Completed`, without claiming a physical pointer release.
`viewer_reports_cancelled_then_completed_interactions` checks what the public
callback observes. Cancellation stops focal inertia without a release impulse.

### Every offset change is a step of the nested scroll channel

[ADR-0209](../../docs/adr/ADR-0209-nested-scroll-connection.md) makes scrolling one
owner-local channel (`scroll::nested`). A mounted `Scrollable`'s `ScrollOwner`
(`scroll/scroll_owner.rs`) is the leaf of its own input and a link in the chain of
every scrollable inside it; a `NestedScroll` puts a user `NestedScrollConnection`
into that chain. A sequence snapshots the chain once (`ScrollSequence`, nearest
first, four links inline), and every delta — a drag on the scrollable's axis, a
wheel or trackpad packet under the binding's latch, an assistive action, a fling or
settle run, a controller jump or animation, a reveal — is dispatched through it with
its cause: `pre_scroll` root to leaf, the leaf's own consumption, `post_scroll` leaf
to root within the per-axis latch. Anchor correction (ADR-0051) is applied inside
layout and is no step.

Runs belong to the sequence that started them: each tick of the scrollable's one
`AnimationController` is a step of the run's sequence and position, identified by a
run tag rather than the run generation. A transferring physics bounds its run at the
edge it predicts; when the run rests there the residual (`boundary_velocity`, the
simulation's velocity at that edge) is offered through `post_fling` nearest first,
and an accepting scrollable runs it from its own place in the same snapshot. The
sequence ends once, after its last run. A new contact, wheel latch or programmatic
command on an owner ends what it drove `Preempted`; a programmatic step never ends a
contact that is still down. A new contact, wheel latch, key press or assistive action on a
leaf also stops the run a scrollable above drives for the fling the leaf handed it
(`ScrollSequence::preempt_runs`), even when the leaf takes the input whole and no
remainder reaches that scrollable: the fling's sequence ends `Preempted` before the new
one starts (`new_wheel_or_assistive_scroll_preempts_handed_off_fling`). A press on a moving scrollable begins the contact's
sequence at the hold; when another scrollable's drag takes the contact the sequence
ends `ArenaLost`. A press catches a release's run (a fling, a snap, a settle) and a
programmatic animation (`ScrollOwner::catchable`; a pager turning to a page,
`a_refused_device_does_not_stop_a_pager_in_motion`), but not a notched wheel's easing:
that goes on under a click, which reaches the content as a tap
(`a_click_during_wheel_easing_taps_and_a_press_on_a_fling_catches_it`). A release whose
run reentrant code takes over (an activity listener that jumps, a physics that moves the
offset) starts no run and ends its sequence at once, not at the next contact
(`a_release_taken_over_by_reentrant_code_still_ends_its_sequence`).

A release's run records the extents it was built for. When layout commits other extents
under it (a lazy list measuring rows shorter than its estimate, an item resizing), the
owner rebuilds the run from the shown offset at the run's current velocity under the same
sequence, at the position notify that follows the layout and, failing that, at the next
tick, before the run's stale delta would carry the offset past the new end. The run's
release record (the extents, the mode and the physics it started with) is the one source
the rebuild reads: the rebuilt run keeps the physics, or the snap target (now clamped to
the new extents), whatever physics or snap policy a rebuild of the scrollable installed
since. A settle whose target both the old and the new extents hold, with the offset where the run put
it, is not rebuilt: it would go the same way, and ask the physics and tell the activity anew. Where layout clamped the offset, or the old
extents cut the settle short, it is. The values of a run are offsets in the viewport it began in, and
a pager's offsets are rescaled with its viewport (`ScrollPosition::offset_from_viewport`), so a turn or
a settle in a window resized meanwhile goes on, page for page, to the page it was going to; in a
viewport of no length it ends there at once, or on the page asked for since the viewport collapsed
(`a_pager_resized_between_pages_moves_on_to_the_page_it_was_going_to`,
`a_pager_squeezed_to_nothing_between_pages_opens_on_a_page`). A run to an offset (a turn, an animation,
a wheel's easing) whose offset layout moved, or whose end it moved, goes on beside its animation by a gap
that closes with what is left of it (`way::Way`), so the offset gets to its target as the animation ends. A
correction moves the target with the content, except one at the start; a target the content ends short of is
the end again once it grows, and what an ancestor took of the steps the run falls short of its target by. A
correction is told from a move by a clamp by `ScrollPosition::corrected_by_layout`
(`a_list_that_shrinks_under_an_animation_goes_on_from_its_end`,
`an_animation_to_an_end_rests_on_it_when_layout_corrects_the_offset`). A turn to a page is such a run to the page's
own offset, which an unpadded pager may be short of, and so is a settle
(`a_pager_on_its_way_to_the_last_page_goes_on_to_it_as_more_come`). A leaf that rested on a target of its snap
policy, an end included, and that new extents leave between two settles as a release from rest would; one that a jump
put elsewhere stays (`ScrollOwner::settle_at_new_extents`,
`a_pager_at_its_end_comes_to_rest_on_a_page_as_more_come`, `a_pager_put_between_pages_stays_there_as_more_come`).
User code the rebuild calls that
moves the offset takes the run over: the obsolete run stops where it is, and a run that code started goes on; a
position notify from inside the rebuild starts no second one, and a physics that panics
ends the run, its failure resuming after the owner's bookkeeping. `ClampingScrollPhysics` returns a release from past an edge to it on a
critically damped spring, at any velocity, rather than refusing a run there
(`a_fling_rests_on_the_end_the_measured_rows_give`,
`a_snap_rests_on_its_target_when_the_end_clamps_the_offset`,
`a_snap_cut_short_by_the_end_goes_on_when_the_end_moves_out`,
`a_rebuilt_run_keeps_the_mode_its_release_started_in`,
`a_rebuilt_run_keeps_the_physics_its_release_started_with`,
`a_rebuild_taken_over_by_its_physics_stops_the_obsolete_run`,
`clamping_release_past_an_edge_returns_to_it`).

Every owner entry point holds one `FirstPanic`: a participant that panics is
closed, told `sequence_ended(Cancelled)`, and the first failure resumes only after
the owner's bookkeeping (runs attached, sequences ended) is done. Owner identity: a change of
controller, axis, orientation, overscroll behavior or parent chain retires the owner. On
the same position, everything it accepted moves to the successor — the contact still
down, the run in progress (its continuation follows the owner that drives it), a held key
and a drop autoscroll — under the sequences they began, so a rebuild mid-drag keeps the
drag and one mid-fling keeps the fling and its bounce; the move calls no participant. A
new physics or snap policy is taken in place and shapes the next step and release, while
a run in progress keeps the simulation or target it started with: a build that writes
`.physics(Rc::new(..))` keeps its owner and the chains below it, and replacing a sheet's
stops never cuts its drag or its settle short. Rows:
`a_fresh_physics_each_build_keeps_the_fling_and_its_bounce`,
`a_fresh_ancestor_physics_mid_drag_keeps_taking_the_remainder` and
`a_new_chain_above_keeps_the_leaf_run`.

Each participant works in its own coordinate plane (`scroll/nested/plane.rs`): the local space of
the box a `NestedScroll`, a `Scrollable` or an `InteractiveViewer` wraps, published by an
`AnchoredBox` each of them mounts (`PlaneSource`, the presentation acquired in a lifecycle hook
and the anchor's `RenderId`). A pass samples every plane of its chain once from the last
complete layout (`transform_to` the root), keeping the last sample while a frame holds the
layout, carries the rest of the step in the presentation's plane and converts the delta, the
focal point, `consumed_by_child` and a velocity at each participant: the linear part of an
affine plane, the chord and the tangent of a projection. A participant that takes all it was
offered takes the presentation's offer exactly, so identity and translated planes, the common
case, round nothing. The latch is per axis of the leaf's plane (`LatchFrame` carries a remainder into it
and back); `held_above` and `leaf_holds` read it by the leaf's own axes. A plane that cannot be crossed
offers its participant nothing, and a runner whose plane has no way back takes its step alone.
Every step names its focal point (the contact, the wheel's pointer, else the middle of the
leaf, set by `ScrollSequence::aim`) and the presentation's `DevicePixelRatio` at the sequence's latest
user input, read from its pipeline cell, which no frame holds (ADR-0415 §5); a
run keeps its release's. Rows: `steps_carry_the_focal_point_and_the_device_pixel_ratio` and
`each_participant_is_offered_the_step_in_its_own_plane`.

A programmatic sequence (`ScrollDevice::Programmatic`: a jump, an animation, a reveal and the
settle after it) asks each connection `accepts_programmatic` once, at its start, and closes
the links that decline (the default, or a panic) before anyone is told, so they hear no start,
step or end; scrollable links are always closed for it, since each scrollable moves for a
reveal in a sequence of its own. `CollapsingHeader`, `RefreshIndicator` and `AnchoredDrag`
decline. Row: `a_participant_declining_programmatic_scrolls_hears_none_of_them`.

A wheel or trackpad sequence ends at its binding latch's idle deadline
(`scroll/nested/sequence_deadline.rs`): after handling each packet, moved or not, the leaf (the
`Scrollable`'s scroll claim, the viewer's plain-wheel pan) reads
`GestureArena::dispatched_latch_end` and moves its sequence's one deadline registration
(`GestureArena::register_deadline`) to the lapse the binding reports, or ends the sequence
there for a packet that ends the latch (an end phase). The poll disarms before it ends the
sequence, which then ends `Released` after its last run; ending any other way withdraws the
registration. The time is the binding's (1500 ms phase-less, 3000 ms phased), so the latch and
the sequence end together. Row: `an_idle_wheel_sequence_ends_at_its_latch_deadline`.

The sequence holds a second deadline for a leaf whose snap policy counts in targets
(`SnapPolicy::step`, ADR-0544 §4). A stream without phases does not say where it ends, so the leaf
settles from rest 150 ms after its last packet, as a run of the sequence through the owner that
serves the leaf then. A phased stream, and one whose latch ends first, settles when the latch does. A
notch whose run a participant cut short settles where that run ends, and a press in the quiet before the
settle holds the wheel as it holds the settle (`ScrollOwner::awaits_settle`).
Any other leaf stays where the last packet left it. Rows:
`a_quiet_stream_settles_a_wheel_before_its_latch_ends`,
`a_packet_after_a_quiet_settle_scrolls_from_what_is_shown`,
`a_contact_before_a_quiet_settle_cancels_it`, `a_phased_stream_settles_when_it_ends`.

A pass is one walk of a sequence through its chain: a step, a hand-off, a release, a start or an
end (`ScrollSequence::pass`). It counts itself into every scrollable of the chain, through the
owner that serves each chain node now (`ChainNode::owner`), for its length. While an owner's
count is nonzero, a `jump_to`, `animate_to` or reveal on its controller is recorded in the
controller's one command slot (`PendingScrollCommand::JumpTo` beside `AnimateTo` and `Cancel`,
the latest replacing the rest) instead of running inside the pass; the controller asks through
the pass hook the `Scrollable` installs with its stop and jump hooks. When the outermost pass on
the owner returns, `ScrollOwner::service_deferred` lands what the slot holds within that pass's
`FirstPanic`, before the dispatch returns: a participant that asks and then panics still gets
its jump, and a position listener's jump runs after the step that published, never inside it.
Requests the landing itself makes are serviced by the same loop, eight at most; past that the
latest waits, with a warning, for the command listener's next notification. A landing jump stops
the owner's run first (its sequence ends `Preempted`, with no residual) and is a programmatic
sequence of its own; a contact, a held key or a drop autoscroll is live input it never ends
(`ScrollOwner::driven_by_input`). User input dispatched from inside a pass (a key a participant
sends) is refused with an error. A jump still waiting when the `Scrollable` lets go of the
controller is written, clamped (`ScrollController::retire_pending_command`); an animation is
dropped. An `AnchoredDrag`'s owner is no link of the chains inside it, so its ancestor
connection counts a pass on that owner itself (`ScrollOwner::within_pass`). Rows: the
`nested_scroll::requests::*` rows and
`a_participant_cannot_dispatch_input_into_its_own_chain`.

A remainder that reaches a scrollable running motion of its own (a settle spring, a fling, a
snap) catches it if the scrollable can take it: `take_remainder` stops the run (`Preempted`) and
moves by the part it takes alone, so a caught ancestor follows the finger instead of the finger
plus its spring. A remainder it cannot take leaves the run going, and a `SideEffect` remainder
takes nothing from a running scrollable; no producer reaches that case today, since a leaf runs
no motion on an axis an ancestor holds. Each scrollable link a sequence moved is owed a settle
(`Link::owed`, set before the scrollable publishes, so a listener's failure keeps it):
`ScrollSequence::release` settles each one with the release velocity on the axes whose latch it
holds and from rest on the others, `ScrollSequence::end` settles what is still owed from rest
before `sequence_ended`, and the leaf releases at zero velocity on an axis an ancestor holds
(`held_above`). Every leaf and device takes this one path: `Scrollable`'s drag, hold and
cancellation, `InteractiveViewer`'s pan, unmount and retirement. A retirement on the same
position forwards the old chain node to the successor's (`ChainNode::hand_to`), so the
remainders and the settle a snapshot owes reach the successor. A scrollable with a live contact
of its own refuses the settle and is settled by that contact's release. Rows: the
`nested_scroll::caught::*` rows and the caught-pager cases of
`participant_panic_consumes_all_and_next_sequence_recovers`.

A scrollable's owners report the activity of its position through one `ScrollActivity`
(`scroll/scroll_activity.rs`), held by the scrollable's state so that an owner replacing another
keeps it; an owner writes `is_scrolling` and the user direction only there, a programmatic
animation's raise included (`ScrollOwner::serve_controller_command`). Four writes end the
activity where no owner acts: the state's own when the fling controller settles, when it retires
an owner for a swapped controller and at dispose (`scrollable.rs`), and an `AnchoredDrag` that
rests its child on an anchor after the drag moving it is gone (`anchored_drag.rs`). A finger that
stops a scrollable holds it (`ScrollPosition::is_held`), until it lifts, goes on as a drag or loses it to another: a
position that neither scrolls nor is held is at rest (`a_finger_that_catches_a_pager_is_told_to_hold_it`). The activity records the direction the user's input last moved the view in (a drag, a wheel packet, a key, an assistive action or a
reveal, a remainder, a release's own velocity), and every run that carries a scroll on reports
that one: a spring started at zero velocity after a lift at rest, after a press that caught a run
or after a key, and a run rebuilt for new extents, whose velocity is its spring's
(`ReleaseStart::Rebuild`). A scrollable that takes a user remainder marks its position as
scrolling, in the user's direction, as its own drag does; one that takes a remainder of motion
the framework drives (`ScrollCause::SideEffect`, an inner settle's spring handed on within the
sequence) raises the activity and reports the direction it recorded, so a spring that runs
against the user's last drag turns no header the other way, so the activity listeners of its
position (a floating header's return and snap, a scroll listener's `Started`) hear a nested scroll
that reaches it. The settle the sequence owes it leaves an idle fling controller alone, so the
activity runs on into the settle's run, and ends it when no run follows
(`ScrollOwner::settle_within`); a run's end ends it otherwise. A key's, a wheel pulse's or a
move's step that starts no run ends the activity after the frame that lays it out, and only if
the owner serving the position then rests: no contact holds the view, no run moves it and the
fling controller is not moving (`OwnerEnv::serving_rests`, read by
`ScrollActivity::end_after_frame`). That owner is the successor of one a rebuild in that frame
replaced, to which the contact and the run moved, so a key or a notch taken during a drag, or
before a run that begins by that frame, leaves the scroll up; the owner schedules
that end before the panic it holds resumes, through the scrollable's post-frame capability, of
which `OwnerEnv` holds the one copy. A drag step's direction listeners panic into the
chain's dispatch's own `FirstPanic`, which the leaf's part of the step is handed, so a participant
that panics later in the step does not displace the first panic:
`a_drag_step_resumes_the_first_of_a_listener_and_a_participant_panic`. Each activity write runs its listeners contained in the entry point's
`FirstPanic`, and so does every stop of the fling controller, whose settled status ends the
activity: a listener that panics leaves the step taken, its direction recorded and the scroll's
end to run. The start of a release's run contains its user code too (the snap policy, the
physics' boundary velocity and ballistic simulation, the simulation's first sample, and the
`Drop` of a simulation that code taking the release over left unused): one that panics starts no
run, and the release ends the activity before it resumes the panic. Rows:
`a_floating_header_returns_on_a_scroll_of_its_nested_body`,
`an_activity_listener_that_panics_leaves_the_step_taken`,
`a_release_policy_that_panics_ends_the_scroll_it_was_to_settle`,
`a_nested_remainder_scrolls_the_outer_view_until_its_motion_ends`,
`a_spring_after_a_lift_at_rest_keeps_the_users_direction`,
`a_press_that_catches_a_spring_and_lifts_springs_in_the_users_direction`,
`a_release_taken_over_by_reentrant_code_still_ends_its_sequence`,
`a_step_that_starts_no_run_ends_its_scroll_after_its_frame_unless_a_run_follows`,
`a_key_pressed_during_a_drag_leaves_the_drag_scrolling` and
`a_nested_settle_handed_to_the_outer_view_reports_the_users_direction`.

A connection that two snapshots of one contact share (a press holding a moving list and
the list moving it) hears the sequence start once and end once: the chain node counts the
snapshots holding each live sequence. A fling whose steps participants took part of still
hands its residual on: the run records how far the leaf lags its own value, and has reached
its edge when the leaf's pixels plus that lag equal it.

Drag autoscroll ([ADR-0211](../../docs/adr/ADR-0211-unified-drag-and-drop.md) §8):
every `Scrollable` registers a drop receiver (`scroll/drag_autoscroll.rs`) around its
gesture area that takes no drop. Each `DragOwner::tick` while a drag hovers within
48 px of an edge (a quarter of a smaller viewport) steps the owner toward that edge at
up to 1200 px/s, slower toward the band's inner side, as `SideEffect` deltas of a
contactless sequence keyed by the drag (its session or its offer); the sequence ends
`Released` when the drag leaves the band or the scrollable, or the leaf reaches its
extent, and a leaf at its extent dispatches nothing, so the scrollable around it, asked
next by the drag machinery, autoscrolls on its own if the drag is near its edge. Row:
`drag_autoscroll_dispatches_side_effect_deltas`.

A step that is not finite is dropped where it enters the dispatcher, the one boundary every
source crosses, so no participant or leaf is offered one. A jump to NaN moves nothing; a jump
whose finite target and offset overflow the distance between them lands its target without a
step (`a_step_that_is_not_finite_reaches_no_participant`). A scrollable past its extent takes a remainder or a drop autoscroll step only toward its range, never
farther than the step and never farther out
(`a_remainder_moves_an_overscrolled_ancestor_only_toward_its_range`,
`drag_autoscroll_from_past_an_edge_moves_by_its_step`). A run has reached the edge it hands
a residual on from within half a device pixel, however long the list
(`a_run_short_of_the_edge_of_a_long_list_hands_nothing_on`).

Keyboard: a `Scrollable` wraps its output in a `Focus` that is not a Tab stop
(`skip_traversal`, no semantics node) and is focused by `autofocus` or by a drag. Its key
handler maps arrows along the axis (line step; orientation and RTL through the resolved axis
direction), PageUp/PageDown and Space/Shift+Space (0.8 viewport, vertical axis), Home and End
to a target offset, ignores command chords and IME composition, and calls
`ScrollOwner::key_scroll`: a press mints a keyboard sequence (`ScrollDevice::Keyboard`,
`UserInput`) that the key's auto-repeats continue and its release ends. A release the focus
manager withholds because focus moved to another unit meanwhile, or a window deactivation with
the key held, reaches the scrollable's node as a key cancellation
(`FocusNode::register_on_key_cancel`) and ends the sequence the same way; `InteractiveViewer`
registers the same on its key node
(`a_held_scroll_key_ends_its_sequence_when_its_release_goes_elsewhere`,
`viewer_key_sequence_ends_when_focus_moves_before_the_release`). A key that cannot move
the scrollable returns `Ignored`, so it bubbles to the enclosing scrollable's own sequence.
A list wheel is a control and so a Tab stop: its position node publishes the focus and has the ring
(`tab_stops_at_each_wheel_and_the_arrows_turn_the_one_it_stops_at`).

`PageView` is a `Scrollable` with a `PageSnap` policy over a `SliverFillViewport`, padded at its
ends by a `SliverFractionalPadding` (below). With a
snap policy the key handler turns whole targets instead: from where a release would rest it asks
the policy for the next target as a 1000 px/s flick either way, so an arrow along the axis,
PageUp/PageDown and Space/Shift+Space (either axis; reading order on a horizontal one) land on
a page, and a key does not play the release spring. Under a policy that steps an arrow asks `SnapPolicy::step` instead, and a page key lands on the target a page on, at least one further (`ScrollOwner::step_by`). `PageSnap` and `AnchorSnap` take the next
target in the fling's direction from a target's own offset as well, and treat half a device pixel
off a target as on it, so a scrollable resting a hair off its page still turns a whole one.
`AnchorSnap` holds offsets, not keys (ADR-0209 §9). `Scrollable::allowed_devices` filters the
drag slot (`DragSlot::allowed_devices`) and the hold on Down; wheel, keys, assistive
scrolls and the controller are not contacts. A `PageController` and a `PageSnap` take their
page length from one `ViewportFraction` (finite and positive, refused with a `Result` where it
is made), and a page shorter than a logical pixel names no page, so a release rests where it
is. Pages narrower than the viewport are centred at both ends by a `SliverFractionalPadding` of
half what a page leaves (`pad_ends`, on by default), computed in layout, so a resize rebuilds
nothing. With `pad_ends(false)` the range ends before the last page's offset (Flutter #115755),
and at its end (`ScrollMetrics::at_the_end`, within half a logical pixel on every display, so
the controller, which reads a position with no pixel ratio, and the snap agree) the current page
is the last and a `PageSnap` release at rest stays, for pages narrower than the viewport. The
pages before the last whose offset lies past that end, at it or within half a logical pixel of
it share it with the last page: the pager never rests on one, and a turn back from the end skips
them. That takes a fraction of 0.5 or below, or one just above where
`(2 * fraction - 1) * viewport` is within half a logical pixel. A range no longer than half a
logical pixel has no end, and its first page stays current. The page count is the
pager's own cell, written by `build` and read by its listener and its page action; it is lent to
the controller, for `PageController::page`, only while the pager is attached
(`PageCountAttachment`), so no count outlives the pager that wrote it. The policy `Arc`
lives in `PageViewState` for the
life of the controller. The scroll view's label is `WidgetsLocalizations::page_label` ("Page N of M" in `DefaultWidgetsLocalizations`); the
page listener rebuilds the page view on every page change to keep it current.

A swipe is a path, and the pages it hides are content, so the pager is a behavioural widget
(ADR-0216): its constructor takes `GestureAlternatives`, mounted around the scrollable below an
`Actions` that answers `PageIntent::{Next, Previous}` by animating one page in page order (300
ms, ease in and out; at once under reduced motion) and declines a turn past either end. The swipe itself stays a scroll of
the channel and performs no command. A plain `Scrollable` and a `CollapsingHeader` take no
alternatives: what they move stays reachable by the scroll keys, the scroll semantics actions
(ADR-0157) and the focus reveal, and their motion operates nothing. Tests: `tests/page_view.rs`
and the matrix row `page_view_with_page_controls` in `gesture_alternatives`.

`PageIndicator` lives in `scroll`, beside the pager it names: `controls` sits below `scroll` and
cannot see `PageController`. Its source is a type, not a flag. `controlled` reads
`PageController::page`, or `initial_page` before the first layout, and offers a tap and the
increase and decrease actions only toward a page that exists. `observed` reads an
`Animation<f64>` and offers neither. The state keeps the last finite position, so a non-finite
sample never moves the dots, and it rebuilds only when the nearest page changes, which is when
the announced "page n of N" (`page_label` again) and the offered actions change. The painter
reads the position at paint time from the source's listenable and draws no motion of its own.
Under reduced motion a tap or a step jumps the pager rather than animating it. Tests:
`tests/page_indicator.rs`.

The `nested_scroll_channel` table holds the channel's rows, each scripted for touch
and mouse, and the `nested_fling_*` and `show_on_screen_*` rows ADR-0209 keeps (both axes, reversal,
local bounce, nearest willing parent, same-controller rebuild, replacement,
equal-edge cancellation, custom physics failure and fresh gesture recovery).
`steady_state_dispatch_through_several_links_allocates_nothing` pins allocation-free
steps through a connection, a scrollable and a connection above the leaf, both while the
leaf takes the step and while its remainder climbs to the outer scrollable. It is a unit
test because the chain and the scroll owner are private; a mounted tree's pointer path
allocates for reasons of its own, so a test through the widgets would not isolate the
channel.

### A scrollbar observes the latest scroll view attached below it

`Scrollbar` installs a scroll observer scope over its child; the latest `Scrollable` at depth zero
below it (no other scroll view between them, found by comparing the nearest
`ScrollPositionScope` each side sees) attaches its position and axis direction, re-attaches
when its controller changes and detaches on unmount. The bar paints as a `CustomPaint`
foreground whose repaint source is the position and the fade, so a scroll frame repaints and
builds no element. Its painter takes the hit over the thumb and track, which keeps the scroll
view's own drag out of the arena there; the bar takes every device, moves the position by
`jump_to` (cancelling a running animation first), pages the track by 0.8 of the viewport and
hands a wheel tick that reaches it to the scrollable's own wheel handling (through the
controller's hooks), so a tick over the bar moves as far, through the same nested chain, as
one over the content. A `ScrollBehavior` adds a bar through
`build_scrollbar`, except over a scroll view an explicit bar above already follows. The
`scrollbar` contract rows (`tests/scrollbar.rs`) pin geometry on both axes, RTL, reverse and
overscroll, zero rebuilds per scroll frame, thumb drag by mouse and touch, paging, the fade
under full and reduced motion, the nesting rule and the behavior's bar.

### A scroll listener subscribes to the positions below it

**Choice:** nothing bubbles. `ScrollListener` installs a scroll observer scope, each
`Scrollable` at depth zero below it attaches its position, and the listener subscribes to that
position's offset channel and its activity channel. From those two it derives a
`ScrollNotification`, a `Copy` value of the change (`ScrollChange::Started`, `Moved { delta }`,
`Ended`, `ExtentsChanged`), the scroll view's `ScrollMetrics` after it and its axis direction.
One enum is matched where Flutter's `NotificationListener` tests a class with `is`, and
`ExtentsChanged` is a variant of it where Flutter's `ScrollMetricsNotification` is no
`ScrollNotification`.

- **Depth is where the listener stands.** A listener hears the scroll views no other scroll
  view separates it from, every one of them, so a callback filters by no depth. A list nested
  inside one of them is heard by a listener placed inside the outer list.
- **Scopes stack.** A scope carries the observers of the scopes above it that sit in the same
  scroll view, and a scroll view attaches to each (`ObservedBy`, one seat for each observer). A
  bar and any number of listeners over one list all follow it, and the behavior adds no second
  bar under any of them that paints one. `ScrollListener::absorb` ends the chain at that
  listener: what it hears, nothing above it does. It is a property of the listener, read when a
  scroll view attaches, not an answer returned for each notification, so no notification is
  dispatched to a listener that would refuse it.
- **A scroll is the position's activity.** `Started` and `Ended` are the edges of
  `ScrollPosition::is_scrolling`, so they pair: a scroll view left in the middle of its scroll
  (unmounted, its controller replaced, another scroll view put between it and the listener) is
  heard to end, and one taken up in the middle of its scroll is heard to start. A jump moves the
  offset outside any activity and is heard as one `Moved`. `Moved`'s delta is the offset's
  change since that position last notified the listener, so the deltas
  add up to the offset's travel while the listener follows it.
- **Extents are heard after the frame that changed them**, from the position's coalesced
  post-frame flush, the first layout of a scroll view included. An offset the new range clamps
  is heard as a `Moved` just before the `ExtentsChanged` of the same flush. A controller handed to a
  mounted scroll view gets the flush handle too, so its first layout is heard.
- **The callback runs in the dispatch that changed the position** (a drag's or a wheel's input
  event, a fling's tick, a jump's call, the post-frame flush) inside a write its `WriterSource`
  opens. A scroll view attaches to and leaves its observers in `apply_view`, the hook that runs
  before its own build begins, and in `dispose`, and a controller swap lands in `did_update_view`:
  no element builds at any of them, so the start or end heard there is delivered in place, its
  writes are accepted and the listener keeps no queue. The `Moved` of a flush carries the reading
  that produced its delta; the `ExtentsChanged` after it is built from the position as it is when
  it is delivered. A callback that moves the position while it hears the `Moved` is heard at once,
  inside the call, and the last notification of the flush still says where the position is.
  Two notifications of one position change are each delivered though the first callback panics,
  and the first panic resumes after both.
- **A notification allocates nothing.** The listener holds one subscription pair for each
  scroll view it follows, made when the scroll view attaches; a scroll step is two `Rc`
  upgrades, one metrics read and the callback.

**Tests:** `tests/scroll_listener.rs`; the heap claim is
`a_scroll_listener_adds_nothing_to_what_a_scroll_asks_of_the_heap` in `tests/perf.rs`.

### Pull to refresh is a participant of the scroll channel

`RefreshIndicator` scrolls nothing itself. It wraps its child in a
`NestedScroll` whose connection takes the remainder a scroll leaf leaves past
its leading edge (ADR-0209): the scrollables in the child keep their own
physics, fling, keys and semantics, and the indicator only decides what the
remainder means. `post_scroll` pulls with `ScrollCause::UserInput` toward the
start; taking the first delta latches the contact to the indicator, so
`pre_scroll` gives a reversing finger its pull back before the list could
move, and the list moves again on the next contact. A list scrolled away
from its top latches itself, so its drag reaches the top and stops there
under the default remainder rule, and pulls on within the contact under the
preset that hands the remainder on at the edge. A fling ends on the extent
and offers its residual through `post_fling`, which the indicator declines;
a wheel, a trackpad pan, keys and assistive steps move a scrollable to a
target clamped to its extents, so they leave no remainder; a bouncing leaf
keeps its own overscroll. The cause check is the contract's (participants
decide by cause, ADR-0209 §2): no leaf offers a non-drag remainder past its
start today, so it guards a future source rather than a present one.
`released` decides once per contact: at least the threshold refreshes,
anything less settles back over 200 ms on the ambient `VsyncScope` (at once
without a clock); a sequence that ends without a
release — cancelled, given to another gesture, preempted — settles back and
refreshes nothing.

The reveal is not built on `AnchoredDrag`. An anchored drag as an ancestor
takes every `UserInput` remainder on its axis, wheel and keys included, and
starts a settle from a fling residual it is offered, so a fling into the top
would reveal the indicator; its release snaps by velocity, so a fast release
short of the threshold could land on the refreshing anchor; and while a
refresh runs the reveal must hold still against pulls. The indicator needs a
threshold on the contact's travel, a release decision independent of
velocity, and a refusal while refreshing, which a participant states
directly.

A refresh is `RefreshIntent`, which the indicator binds with its own
`Actions` above its `GestureAlternatives`; the pull performs the
alternatives' first command through `CommandHandle` like every other path
(ADR-0216), after the frame, outside the scroll chain, so the refresh may
scroll the content it refreshes. `RefreshIntent::command` builds that
command with F5 and the platform's reload chord, and a first command with
another intent is reported. Starting commits the refreshing phase before
`on_refresh` runs, so a reentrant request, a pull, the custom action, a key
or the control while it runs is refused. The future `on_refresh` returns
runs on the owner's `AsyncDriver`; the driver polls it at the start of a
frame, so its completion reaches the next frame and the frame path never
waits. One refresh runs at a time, as one task. Unmounting drops the task,
which drops the future unfinished, and leaves the controller idle.

`RefreshController` is the caller's view of the phase and the pull; a
rebuild with another controller hands it the running refresh and the pull
and leaves the outgoing one idle, and a rebuild with none keeps the current
one. The overlay is the only part of the indicator that rebuilds while a
contact pulls; the content rebuilds for its own reasons (a drag gives the
list the focus). **Tests:** the `refresh_indicator::*` rows of
`nested_scroll_channel` (release past and short of the threshold, the
give-back, wheel, trackpad momentum, a fling into the top on both remainder
rules, cancellation, refresh during refresh by pull, custom action and key,
completion on the next frame, unmount mid-refresh, the horizontal axis from its reading
start in both text directions, a
replaced configuration and the misplaced-command diagnostic);
the input-path matrix row `refresh_indicator_with_a_visible_control` in
`gesture_alternatives`;
`refresh_indicator_spins_while_refreshing` in `activity_indicator`.

### `CollapsingHeader` sits above its body and moves through the channel

**Choice:** the header is a `Column` of the header box and the body, not an overlay: the
body is laid out in what the header leaves, so the header can never cover a row, and a row
that keyboard or assistive focus moves onto is revealed by the body's own scrollable (WCAG
2.4.11 holds by construction rather than by an obscured-inset every reveal must subtract).
The header box lays its content out at the expanded extent from the top and clips it to the
current one. Its collapse is a `NestedScrollConnection` (`HeaderModel`) put above the body
with `NestedScroll`: a positive vertical step collapses it, a negative one expands it, each
in `pre_scroll` (`HeaderOrder::BeforeContent`) or `post_scroll` (`AfterContent`, so the
channel's latch decides whether the remainder at the content's edge reaches it within the
sequence or only on the next one). It takes `UserInput`, `Momentum` and `SideEffect` steps,
so a fling collapses it with the run's own deltas under the releasing sequence, and never a
`Programmatic` one, so a reveal or a controller jump moves the content alone. A fling
residual the content leaves at its edge is accepted only where the header takes that
direction after the content; it coasts under `ClampingScrollPhysics`, or settles through the
snap policy. With a `SnapPolicy` the header settles once no sequence that reached it is still
live, at the velocity of the release that ended the last one, unless that one ended
`Preempted`; the policy sees the collapse as a scroll over `0..expanded - collapsed` with a
viewport of that length, so `PageSnap::new(ViewportFraction::FULL)` rests on either end. Settles share the
scroll owner's snap spring (`settle_spring`, `snap_target`) and run on an unbounded
controller whose value is the collapse offset; user input stops them; without a
`VsyncScope` a settle jumps to where it would rest.

For assistive technology the header is a labelled `Banner` landmark. ARIA admits
`aria-expanded` on controls only, so the banner has no expanded state: its `ScrollUp`
expands and its `ScrollDown` collapses (the Android app bar's precedent), each offered only
where it moves the header. A `ScrollIntoView` reaching the banner for content it clips in
part expands it; content it clips entirely is not published. Equal extents give a header that
takes nothing and offers no scroll action; `HeaderExtents::try_new` refuses extents that are not
finite, negative, past `HeaderExtents::MAX` or inverted. Vertical only: a horizontal header
(and its RTL reading) is not built. The header takes no `GestureAlternatives`: its collapse is
what scrolling the body does, never an operation, and what it clips stays reachable by the
banner's scroll actions, the focus reveal and the body's scroll keys, which these rows pin
(ADR-0216 §1). **Tests:** the `collapsing_header_*` rows of `nested_scroll_channel`.

### Floating header snap ownership

`SliverPersistentHeader`'s floating host and `SliverFloatingHeader` follow the
enclosing scrollable through one `SnapTrigger` (`scroll/snap_trigger.rs`), which
shares scroll-edge state between its activity listener and build through an
owner-local cell. The listener commits the latest command before requesting a
rebuild; neither a borrow nor a lock spans that request. Command epochs refuse
permanently at exhaustion and retain the last admitted command, verified by
`exhausted_snap_epochs_never_reissue_a_command` with a private counter seed. A trigger that
follows another position (a header moved into another scroll view) restarts its edges and
direction from that position and keeps only its epoch, so a scroll of the old view never snaps
a header in the new one: `a_header_moved_to_another_scroll_view_mid_drag_follows_only_its_scrolls`.
A position already scrolling when it is followed stamps a stop, as that scroll's rising edge
would have, so a snap the old view started yields to it:
`a_header_moved_into_a_scrolling_view_stops_the_snap_of_its_old_view`.

Each state builds its snap controller on the subtree's frame registry in
`create_state` and rebinds it in `did_change_dependencies` (a no-op on the
same registry); the render object holds it for the state's whole life. `a_floating_header_snaps_open_when_a_scroll_ends_past_half`
runs its snap on the window's frames. `an_active_floating_snap_migrates_and_unmounts` exercises floating and
pinned-floating headers through real pointer release, checks continuous reveal
across a registry replacement, advances the unfinished snap from the new registry,
and removes the subtree while it is active. Removal withdraws frame registration
and prevents later delegate builds.
`unmounting_a_floating_header_mid_snap_cancels_the_snap` retains the original
future through the host's actual disposal method and checks immediate cancellation,
withdrawal before the continuation, reentrant registration and repeated disposal.
This private seam is necessary because the renderer discards the future returned
when starting the snap; the public mounted case separately proves the gesture and
unmount entry points.

### A fade hands its animation to the render object

`FadeTransition` and `SliverFadeTransition` are views of `RenderAnimatedOpacity`, in a box tree and in a
sliver tree, with no state between: the render object holds the animation in a `Tracked` field
(ADR-0521 §6), and an update that brings another listens to that one in its place. The caller owns the
animation run; the subscription ends at detach or owner release. Opacity changes leave scroll geometry
unchanged.
`sliver_fade_keeps_geometry_and_retargets_paint_and_semantics` observes submitted
layer alpha, zero-opacity semantics, retained identity, replacement, stale source
silence and source retirement after unmount through a real viewport.

### `AnchoredDrag` is a `Scrollable` whose pixels are the drag's offset

**Choice:** `AnchoredDrag<K>` composes the channel's own leaf instead of a second drag path
(ADR-0209 §9). It builds a crate-private anchored `Scrollable` over the controller's
`ScrollController`, whose extents are the lowest and the highest anchor and whose snap policy
is the `AnchorSnap` a `DraggableAnchors<K>` builds once per set (the set keeps the keys, the
policy the offsets). The scrollable's orientation is the opposite of the scroll convention
(`BottomToTop`, `RightToLeft`, or `LeftToRight` under RTL text), so its pixels are the child's
offset: down, or toward the reading end. The anchored role drops what a scroll view adds: the
wheel claim (a wheel scrolls what encloses the drag), the drop autoscroll, the scroll semantics and the position
scope; its arrow keys move to the next anchor the way they point. Its owner reports every
offset change with its cause through `OwnerEnv::motion`, which the drag turns into the current
anchor (the last one a move arrived at, past or onto it, from elsewhere) and a frame-aligned
`SelectionClick` for every arrival at another anchor but a programmatic one, so settling back
where a drag already arrived plays nothing.

For the scrollables inside it the drag publishes a chain node whose participant is a
connection parented to the drag's own chain, not the drag's owner: their remainder on its axis
moves it (`UserInput` only), their release (or, without one, the end of their sequence)
settles it with `ScrollOwner::settle_from_inside` under the same sequence id in its own chain,
and a fling residual it was not already settling for starts that settle; each call is a pass on
its owner, which is no link of the inner chain, so a request made from it waits for the call to
return. The channel's own settle of the scrollables a sequence moved does not replace
this: the drag as an ancestor is a connection with rules of its own (user input only, a fling
settles it). Replacing the anchors commits the set, hands the new
policy to the owner in place and, unless a contact holds the child, animates it onto the
current anchor's new offset. Unmounting (or swapping the controller) puts the child on the
nearest anchor at once. Assistive increment and decrement move to the next and the previous
anchor by offset through `ScrollOwner::move_to`. The node is a slider; named with
`AnchoredDrag::semantics` it reads its label and the current anchor's description. A drag
is a path (ADR-0216), so the constructor takes `GestureAlternatives` whose commands name
`AnchorIntent::{Next, Previous}`, which an `Actions` above them answers by the same move as
the slider's; their row is the drag's one stop of focus traversal (the scrollable inside is
none), and a `Shortcuts` above the row maps the arrow keys along the axis, in reading order
on a horizontal one, to the intent, so a key there moves the drag as it does once a drag has
focused the scrollable. At either end the intent is disabled and a key bubbles on. A swiped
row builds its drag with the crate-private `AnchoredDrag::inside`, without a slider or
alternatives, since the row's own alternatives perform its outcomes. The matrix row is
`anchored_drag_with_anchor_controls` in `gesture_alternatives`. The child is translated by a
`RenderAnimatedTransform<Shifting>` that follows the offset in logical pixels, so a move patches a transform layer and
rebuilds nothing; the child sits in an opaque `Listener` and the scrollable defers
hit-testing to it, so the drag is hit where the child is painted and the strip a drag
uncovers reaches what lies under the drag. `offset_listenable` is the position's own
listenable, which hears each move as the drag publishes it, before the frame that shows it.
**Tests:** the `anchored_drag_*` rows of `nested_scroll_channel`, among them
`anchored_drag_is_a_tab_stop_and_a_named_slider` and
`anchored_drag_offset_listenable_follows_every_move`; `dismissible_slides_without_rebuilding_per_frame`
pins the rebuild-free motion.

### `InteractiveViewer` is a channel leaf that is no scrollable

**Choice:** the viewer leads its own sequences through the same `ScrollSequence` a
`Scrollable` leads, snapshotted from the chain node above it (`ScrollSequence::above`), not
through a `ScrollOwner`: its offset is a matrix, not pixels. A contact's pan (the transform
slot's focal motion; the scale and rotation apply about the focal point first) is a
`UserInput` step under the contact's sequence id, read from the arena while it dispatches;
the viewer consumes what `contain_transform` admits and the chain takes the rest within the
latch. A native trackpad pinch transforms the viewer directly. Its release and its cancel go
through `ScrollSequence::release` and `end`, which settle every scrollable the pan moved under
the same id, so a pager the photo's remainder moved lands on a page (from rest after a cancel);
the viewer's friction run covers only the axes it holds, each tick a `SideEffect` step of the releasing sequence, and offers no residual
at its boundary (it overshoots there, below): under the default remainder rule the ancestor
moves on the next contact. Under `WheelScaleGate::CtrlWheel` a plain wheel packet pans as a step of
the binding's latch, which the viewer starts only when it can move; arrows are a keyboard
sequence per press whose repeats continue it. The constructor takes `GestureAlternatives`; the
viewer answers `ZoomIntent` below them, its double tap performs their first command through a
handle resolved under its own `Actions`, and its semantics node publishes the scale as a
numeric range.

The viewer itself is a few pure functions over a matrix, `MatrixRules`. The gestures are
`SceneGestures<R: SceneRules>` (`scroll/scene_gestures`), which knows no matrix: the rules say
where a step leads from a place, how a place looks past its bounds and how large a scene is
shown, and nothing in them changes while they are asked, so a wheel tick is judged before it is
claimed (ADR-0613 §2). Everything the callbacks share lives in one
`MountedScene` in the element state, updated by `did_update_view`, so a rebuild between two
events of a gesture keeps it. The handlers are wired once for a configuration. A move of the
scene builds nothing but its semantics node, and that only where the scale changed:
`RenderAnimatedMatrix` follows the controller, which counts the gestures and the runs of every
view that move it.

Snap-back keeps the place inside the bounds and what shows past it apart: `MountedScene` holds
the gesture's unresisted travel past the bounds (pixels per axis, the logarithm of the
scale) and the stretch it shows (`scene_gestures/stretch.rs`: travel through
`d · (1 − 1/(0.55·x/d + 1))` for a pan, `d` the viewport side, and the same curve with half
an octave as `d` for a scale), and publishes the stretch over the in-bounds place; a
value written to the controller from outside replaces both. Only a contact pan on an axis
the viewer already holds stretches, so the first motion at an edge still latches the
ancestor. A release with a stretch runs a critically damped spring of the stretch's
fraction instead of inertia; a friction run the boundary stops records its velocity on the
stopped axes and, at the next frame, becomes a spring overshoot out from the bound and back.
Both are the sequence's last run and end it `Released`; a new contact preempts them and turns
the stretch back into travel, and every path that is no gesture first collapses it. A pinch
accumulates in logarithms, so two extreme cumulative native factors cannot overflow their
ratio.

Every gesture has its three alternatives (ADR-0216 §1): the pinch's are `ZoomIntent`, the
pan's `PanIntent` — a 53-pixel step toward a side, as the viewer's own assistive sequence,
for the alternatives' controls — besides the arrows and the scroll actions. A contact on the
viewer focuses its alternatives' row (the node read below them by a probe), the way a drag
gives a `Scrollable` its keys. **Tests:** `photo_in_pager_hands_pan_remainder_to_pager`,
`viewer_pan_past_its_boundary_stretches_and_snaps_back`,
`viewer_fling_into_its_boundary_overshoots_and_settles`,
`photo_in_rtl_pager_turns_toward_the_reading_end`,
`viewer_inertia_is_a_side_effect_of_the_releasing_sequence` and
`plain_wheel_pans_the_viewer_then_leaves_its_edge_to_the_list` in `nested_scroll_channel`;
the `interactive_viewer::viewer_*` rows of `pointer_and_gesture_recognition`; and
`interactive_viewer_with_zoom_controls` and `interactive_viewer_with_pan_controls` in
`gesture_alternatives`.

### A carousel is a `Scrollable` over keylines, and every move goes through its position

`Carousel` is a horizontal `Scrollable` whose viewport holds one `SliverCarousel`; the
geometry both read is `CarouselGeometry` (keylines measured against the viewport, spacing and
count), so the sliver, the snap policy and the controller agree on where every item rests by
one computation. A `CarouselController` move and an autoplay step are programmatic scrolls of
that position, so any user input takes over from them; `KeylineSnap` selects the
`SnapPolicy` the carousel installs, and `SingleAdvance` counts its one item from the item at
the start of the drag (`SnapPolicy::target_from`, which `ScrollOwner` passes the contact's
starting offset), so a long drag still moves one item. The active item is recomputed from
the scroll listener and delivered after the frame, as `PageView` delivers pages ("`PageView`
reports page changes after the frame, in order"), with no borrow held, so
`on_index_changed` may move or unmount the carousel. A wrap from the last item to the first
scrolls back over the items between, and each is active on the way.

Autoplay is a timer bound to the frame clock only while it may run (a `TickerMode` that moves,
motion not reduced); a pause stops it without releasing it. A timer with no frame clock settles
at once, so a step checks that the timer is still bound before it restarts it; otherwise reduced
motion would step every frame. The pause control is drawn by the carousel, theme-free like the
gesture menu, as the first item of its column, and pressing it, focus within the carousel, a
press, a hover or the app leaving the front pause it until the control or
`CarouselController::resume`, as does a screen reader's cursor entering an item
(`Semantics::on_assistive_focus_within`) on a platform that reports the cursor
([Accessibility bridge fidelity](../../docs/gaps.md#accessibility-bridge-fidelity-properties-and-announcements)
says which do). `carousel::reduced_motion_stops_autoplay_and_moves_at_once`,
`carousel::single_advance_moves_one_item_from_where_the_drag_began` and
`carousel::index_changes_are_heard_once_each` pin the three.

### A list wheel keeps the item it is heading for

An offset of a `ListWheelScrollView` means an item only through its `WheelRun`: the item extent and the
count (`scroll/list_wheel/run.rs`, ADR-0544 §3). The view's state owns that one value and lends it to
the controller and to `WheelSnap`; the selected item is computed from it and the offset, and nothing
stores it. `WheelRun::succeeded_by` replaces the run whole when the view changes and answers the
offset that shows the same item: the one at the target of a motion in flight, else the nearest one, as
far from the centre as it stood. Where the item kept its slot and the extent is the same, nothing
moves and the motion goes on.

The new offset goes through `ScrollOffsetWriter::restate`, which tells the viewport and the nodes that
describe the position but no scroll listener, and brings the new range along, so that a jump made
before the next layout is not clamped to the old one. Where the offset stands and the count alone
changed, the range is the old one until that layout. The run and the offset are both in place before
the end of a motion is told. While there are no items the run keeps the one asked for.
`on_selected_item_changed` runs after the frame, with the item selected then, where it is another than
the last one told. A controller drives the wheel given it last, and the one before when that one leaves:
in a rebuild that moves it, the wheel it leaves may let go before or after the other takes it.

A looping wheel is the same wheel over 2^31 slots, begun beside slot 2^30 (`WheelRun`'s `Items::Loop`).
A slot shows item `(slot - base) mod count` in turn `(slot - base) div count`. A change of the count or the
order leaves the slot and its turn and moves `base`, so the wheel stands still. The sliver counts slots;
`scroll/list_wheel/copies.rs` builds a slot's item, keys it by its turn and its own key, so that two copies
in sight keep a state each, and announces it as its item in a set of `count`. Home and End ask
`ScrollViewConfig::items`, which a looping wheel answers with the ends of its turn. The same items name
the wheel's position for a platform (`RenderSemanticsAnnotations::with_scroll_items`). A reveal, by focus
or by assistive technology, turns the wheel until the item that holds the target is in its middle, unless
that item shows where the wheel would rest now (`PlaceOnWheel` in `scrollable.rs`); assistive technology
then only stops a wheel in motion.

Rows: `a_wheel_keeps_its_item_when_its_extent_changes` (at rest, in a notch, a turn, a fling and a
drag), `a_motion_goes_on_where_the_change_leaves_its_item_its_place`,
`a_wheel_whose_items_arrive_late_stands_on_its_initial_item`,
`a_wheel_follows_its_items_key_when_the_order_changes`,
`a_wheel_reports_its_selected_item_once_per_change`,
`a_selected_item_the_data_loses_before_the_frame_is_not_told`,
`a_controller_moved_to_another_mounted_wheel_drives_that_one`,
`a_looping_wheel_keeps_its_item_when_its_extent_count_or_loop_changes`,
`a_looping_wheel_of_three_items_keeps_a_state_for_each_copy`,
`an_assistive_reveal_centres_a_cut_off_wheel_item`, `focus_on_a_cut_off_wheel_item_centres_it`,
`a_wheel_publishes_its_item_and_a_looping_one_no_pixel_position`; in `flui-rendering`,
`an_offset_said_anew_is_published_and_heard_only_as_an_extent`.

### `PageView` reports page changes after the frame, in order

**Choice:** the controller's listener is `Send + Sync` (a foundation
`ListenerCallback`) and cannot hold the owner-local callback or its writer. It
keeps the synchronous `round(page)` dedupe, records the page (when a callback is
installed) and schedules the page view's rebuild. `build` hands every recorded page to the local post-frame
lane, one entry per page. Each entry holds only a weak reference to the
state's delivery target and runs the callback current at that moment inside
a write the state's `WriterSource` opens. So the callback runs after the
frame that next rebuilds the page view (one frame later for a
change seen during input; two for one seen during layout, whose rebuild
lands in the next frame), never inside a build, with every page a frame
recorded in order. A page recorded before a rebuild reaches the rebuilt
callback. A page view unmounted before its rebuild records nothing to the
lane, and one unmounted after its rebuild queued a page fails the upgrade,
because `finalize_tree` drops the state before the lane runs; either way it
delivers nothing. Without a post-frame lane the pages are dropped with a
warning. A callback that panics loses only its own page, and the panic
leaves the frame on the post-frame lane rather than from inside a scroll
listener; the pages after it run on the next frame. The
same accepted latency as `AnimatedSize` and `Dismissible`. **Tests:**
`tests/page_view_events.rs`.

### Animated lists diff by key and keep leaving items in place

`AnimatedList`, `AnimatedGrid` and `SliverAnimatedList` share one stateful
sliver and one keyed diff (`scroll/animated_list/roster.rs`). Keys are computed
once, when the view is constructed, and a duplicate panics there with a `BUG:`
message naming it. The merge keeps every new item in its new order and files
each dropped key right after the key that preceded it, so a leaving item holds
an index slot beside its old neighbour; the lazy builder and the key lookup
both count it. Each entry owns a driver for its presence (`Trigger::Controller`
of an `Animate::transition`), so a key returning mid-exit reverses the same run
along the exit's effects, and its keyed element (the salted repaint boundary
over a keyed wrapper) is reclaimed wherever it now sits. Only the item builder
captured when the item was last present renders a leaving entry: the caller
rebuilds nothing. An exit that cannot run (already absent, or refused) is
dismissed at once rather than left in the roster. The dismissal callback only
sets a flag and schedules a rebuild; `build` sweeps dismissed entries and drops
them after the roster borrow ends, each withdrawing its driver even during an
unwind. Placement is the sliver's FLIP (`flui-objects`, "Lazy slivers slide a
moved child only across a roster change"); the state advances its generation
whenever order or membership changes, a sweep included, so the followers of a
dropped item slide up.

A staggered entrance (`stagger(effects, stagger)`) plays for the items the list
mounts with, while the mount frame's window is open; a post-frame callback
closes it, so an item first scrolled in later rests rather than waiting out a
stagger delay for its index. Rows `a_removed_item_plays_its_exit_and_then_drops`,
`a_key_returning_mid_exit_reclaims_its_element`,
`swapped_items_slide_between_their_places`, `a_duplicate_key_panics_naming_it`,
`an_item_entering_the_band_takes_its_place_without_sliding`,
`a_resized_item_moves_its_followers_at_once`,
`reduced_motion_lands_every_change_on_the_next_frame`,
`grid_tiles_slide_between_cells`,
`a_staggered_list_mounts_its_items_one_after_another` and
`a_panicking_item_drop_leaves_the_list_working` pin these through mounted trees.

### A tree sliver owns its expansion, its rows and its reveals in one model

`TreeSliver` (`scroll/tree_sliver/`) keeps what was decided for each node's
expansion (`Expansion`), the roster of visible rows and the animation of each
block that is revealing or hiding in one `Model`, held by its state and reached by a
`TreeSliverController` through a `Weak`. A command that finds the model gone is
refused with `TreeCommandError::Detached`, and one that arrives from code the
model runs while it holds itself (a `TreeNodeSource`, a node's `Eq`, `Hash` or `Clone`) with
`Busy`.

- **A controller drives one tree at a time.** The first live tree given a
  controller holds it (`Holding`). A second tree given the same one while the
  first lives waits for it and builds its rows with a controller of its own;
  when the first tree lets go (its element is disposed, or it is given another
  controller) the oldest tree still waiting takes its place, and a tree that
  lets go while it waits leaves the list. So a tree that replaces another in
  one build takes the controller over, whichever of the two the framework
  reaches first, and disposing a tree that only waited detaches nothing.
- **The source is asked when a node expands.** A toggle asks the node's
  children before it changes any state, then edits the roster at once: an
  expansion inserts the node's visible descendants, a collapse keeps them until
  its block's animation settles. A second toggle while the block animates turns
  its clock back from where it is. Without a duration, or without a `Vsync`
  above the tree, a toggle changes the rows at once. Under the platform's
  reduced-motion policy it does too: a block's clock is an
  `AnimationController` of `AnimationBehavior::Normal`, which the motion clock
  settles at its first sample (`flui-animation`, `controller/policy.rs`), the
  seam the implicit animations go through, so the tree reads no policy of its
  own. A walk of the source shows each node's children once: a node the walk
  met already, the node being expanded and a node whose children the roster
  already shows are shown without their children, on a mount and on a toggle
  alike, and the walk stops at 2^20 rows; both refusals are logged. The mount
  is one walk from the roots, so a node that starts expanded has its children
  asked once.
- **A node starts as its source says when it gets a row.** The walk asks
  `is_initially_expanded` of each node with children that nothing was decided
  for, at mount and under a node that expands later alike, and a node that
  starts expanded is walked as expanded and decided so. `Expansion`
  (`expansion.rs`) keeps every expanded node and each collapsed node that would
  start expanded, so a node a command collapsed does not reopen, and a node
  with no row and no decision answers a command as its source says it starts.
- **A toggle runs the application's code before its first change.** The
  source's answers, a node's `Eq`, `Hash` and `Clone`, the copy of rows a
  revision still holds (`Roster::unshare`) and the end of the oldest animation
  when the tree is at `MAX_TREE_REVEALS` all run before the node's expansion,
  its rows or its clock change, so a panic in any of them leaves the three as
  they were. The node is decided before its clock turns or starts: a clock that
  turned under a node decided the other way would settle where nothing ends
  its block.
- **Code the tree does not own runs after the model commits.** Every command,
  `build` and lifecycle hook runs through `commit_model`, a
  `flui_foundation::panic::commit` that queues the release of what the model
  retired before the change runs: the nodes, rows, animations and rosters the
  model lets go of are kept by `Retired` (`retired.rs`) and released once the
  borrow ends, whether the change returned or panicked, each on its own, so a
  `Drop` that panics finds the expansion, the roster and its edit number
  already in step, and the first panic resumes after every release. A value
  the model may still hand on (the rows and levels of a walk, a copy of the
  rows, the node of a new animation) is held (`Held`), so a panic that unwinds
  past it keeps it for that release and drops it nowhere else. A walk clones
  no node: it tells the nodes it met apart by their hash and their rows.
- **Settling happens in `build`.** A clock that settles schedules a rebuild,
  and `build` ends every settled block, looking again from the oldest after
  each, since ending one drops the animations of the blocks inside its rows: a
  collapsed node's rows leave the roster with them. A block's animation stays
  in the model until its rows are gone: finding and removing them runs the
  node's `Eq`, `Hash` and `Clone`, and a panic there leaves the block with the
  animation that ends it. A settled clock asks for one build, so the build that
  failed asks for the one that ends the block again, `SETTLE_RETRIES` (3) times
  until a settlement completes: a panic that persists stops asking for frames,
  and the next command builds the tree again. At most `MAX_TREE_REVEALS` blocks
  animate; a toggle that may start one more ends the oldest first.
- **The roster is copy on write.** Each revision handed to `RenderTreeSliver`
  holds the rows as they were (`scroll/tree_sliver/roster.rs`); the next edit
  copies them once, `O(n)` per batch of edits between two builds, is numbered
  in a log of the latest 64, and hands the rows it removes back to the model to
  retire. The roster hands out one revision between two edits, so the builds
  between them share it and the node index it builds on the first key lookup.
  A changed source, extent rule (`TreeRowExtent::same_as`) or controller
  starts a new roster, which the render object resets on, and drops every
  running animation; the expansion is kept. A revision tells the render object
  where a row of an earlier one went by its node (`TreeRowDelegate::row_of`),
  so the row at the top of the viewport stays there across a new roster and
  across more edits than the log keeps, when the new revision still holds that
  row's node (ADR-0417 §4).
- **A row follows its node.** Each row is keyed by its node (`ValueKey`), and
  the sliver finds a key's row through the revision's node index, so a row's
  element and state move with it when rows are inserted or removed above it.
  A row is a tree item inside the sliver's `Tree` collection whose level is its
  depth plus one, whose position and set size describe its place among its
  siblings and which, with children, publishes whether it is expanded.
  A row of a block that is revealing or hiding is wrapped in an `ExcludeFocus`
  that excludes until the block settles: already-mounted residents stay out of
  focus while a reveal hides them, and absent rows hidden whole by the reveal
  are not built.

The tests of `tests/tree_sliver.rs` pin these through mounted trees.

## Reorderable lists and swipe rows

### A reorderable row is a drag session over its own list's rows

`ReorderableList` moves nothing itself. A row's move is a drag-and-drop session
that stays in the window (`DragReach::Window`), carrying the row's list and its
model key. The list is one `DropTarget` that accepts only drags of its own rows and
reads from their layout where a drop lands. The drop reports one
`Reorder` with `to` counted after the item leaves `from`, and the app moves the
item and rebuilds. Rows are keyed by the model key, so the element, the state
and the focus follow the item. A row alone in its list has no moves, and the menu around
its content goes; the content is under a `GlobalKey` of the row's own, so its state and a drag
by its handle stay (`a_row_left_alone_keeps_its_state_and_its_drag`).

The handle drags on the list's axis (`MultiDragAxis`), which makes it the
innermost same-axis member over the list's scroll, so it wins the contact
(ADR-0208 §2). The drag then follows the pointer freely. Its whole box takes
the press. On touch and pen a long press on the row drags it too; the row's
menu hold hands the contact to the drag, and anything deeper that wants the
long press (a `SelectionArea`) wins it. The default handle sits at the reading
start, because keyboard focus reveals the row's menu control at the trailing
edge. A drag shows the row's label, a plate of the row's size when it has
none, or what `feedback` builds, never the row's content built again: that
would mount a second copy of what the row owns alone.

The moves are commands on the row (ADR-0216 §2): a context menu that the
handle's tap and every menu trigger open, or visible controls when the list
asks for them. The row's own `Shortcuts` bind Alt with the arrows, Home and
End. Every move, dropped or commanded, is announced with the row's name and new
position. The list has roving focus (`ListView::focusable`), whose row marker
pins the focused row, so a row moved far down a lazy list keeps its focus.
Rows `a_handle_drag_reports_one_move_counted_after_removal`,
`a_touch_long_press_drags_a_row_and_a_mouse_needs_the_handle`,
`a_drag_that_does_not_drop_moves_nothing`,
`the_preview_follows_the_drag_over_the_rows`,
`the_move_commands_move_a_row_and_announce_it`,
`a_dragged_row_scrolled_out_of_the_band_still_drops`,
`a_long_press_on_selectable_text_selects_and_the_handle_still_drags`,
`moving_a_row_to_the_end_of_a_long_list_keeps_its_focus` and the matrix row
`reorderable_list` pin these.

`ReorderableGrid` is the same session over a `GridView`'s tiles, one module and one
row type with the list. Its moves add the two arrows across its rows, and a row's width
and order are read where they are decided: the grid wraps the app's delegate in one that
records each layout it gives (tiles per row, and whether either axis runs against the
screen), so the commands move by the rows on screen after a width change or in a
right-to-left locale, and no column count is configured apart from the delegate. A tile's
handle drags it any way (`MultiDragAxis::Free`), and `PanClaim::None` around it keeps the
contact from the grid's scroll, which would otherwise take a free drag's motion along its
axis (ADR-0208 rule 1). The default handle sits in a band above the tile's content. Rows
`a_tile_dragged_by_its_handle_moves_onto_another_tile`,
`the_grid_moves_go_along_a_row_and_by_a_row`,
`the_row_moves_follow_the_rows_the_grid_lays_out` and the matrix row `reorderable_grid` pin
these.

### A drag's rows make room, and its item lands

While a drag runs, the list shows its rows in a second order: the order of the model
with the first running drag's item moved to where a drop would put it. That item's row
stays mounted and laid out as the gap, painted at zero opacity through a wrapper every
row has, so a row keeps its element and state when it becomes the gap and when it lands.
The gap opens where its middle is nearest the pointer, and the rows between make room.
Each place is measured where the rows will be, not where a slide paints them now: the
sliver tells the list which rows it placed and how far each is from its rest
(`flui_objects::PlacedBand`). A gap's middle depends only on the rows before it, so a point
of the list is one place wherever the gap is now and however the drag came there, beside a
longer row and past the last one too. In a list only the distance along it counts. A second
drag, whose item leaves no gap, is over the row that rests there.
Rows that leave under a drag leave the gap last at most. `reorder_model.rs` holds a list
each way and a grid to this with three pointers at once.

Every slide is one FLIP placement (`flui_objects::Placement`, as `SliverAnimatedList`
uses it): a placement record per item, kept by key across builds, one 250 ms clock for
the list, and a generation the list advances whenever the order shown changes, a drop or
command included. A row whose laid-out place changed is painted from where it was and
slides to where it is. A drop or cancel adds one push to the dragged item's record
(`PlacementSlot::displace`): the distance from the row's painted place to where the
proxy was let go, read before the end is laid out, so the row lands from there on the
same clock. The proxy is the drag's feedback, dressed by `proxy_decorator` with a 150 ms
lift (elevation 6 and 102 % by default); it lifts from the row's box, not from the
handle, because `Draggable`'s feedback frame adds the handle's place in the row to the
grab. `on_reorder` runs at once on a drop, before the landing, and the landing follows the
item's key, so the app's rebuild carries the same row. Every clock binds to the
presentation's frame registry, so under reduced motion the lift, the room, the landing
and a command's slide land on their next frame. A list that unmounts disposes its clocks,
and the drag's own unmount takes the proxy with it in the same frame. Rows
`a_dragged_row_lifts_and_the_rows_make_room`,
`a_drag_goes_back_to_the_row_that_made_room`, `a_drag_over_a_longer_row_keeps_one_place`,
`a_dragged_row_keeps_its_place_as_rows_leave`,
`a_dropped_row_lands_from_where_it_was_let_go`,
`a_cancelled_drag_returns_the_row_to_its_place`, `a_move_command_slides_the_rows`,
`reduced_motion_moves_the_rows_at_once`, `a_drag_that_does_not_drop_moves_nothing` and
`a_dragged_tile_makes_room_across_the_rows` pin these.

### `Dismissible` and `SwipeActions` are swiped rows over one `AnchoredDrag`

**Choice:** both live in the `swipe` module, in a layer of its own above `context_menu`,
`scroll` and `navigator`. They compose `AnchoredDrag` (in `scroll`), so they could not stay in
`interaction` below it; above `context_menu`, a swipe row composes the theme-free menu as a
`ContextMenuArea` around itself (`SwipeAlternative::ContextMenu`), while a design package
passes its own `MenuPresenter` (`SwipeAlternative::PresentedMenu`). No
presenter is injected downward and `interaction` names no menu.

A row's stops are an `AnchoredDragController` over a closed set: closed, the leading and the
trailing actions (`SwipeActions`, `ACTION_EXTENT` per action), and out at the row's committed
extent (a full swipe, or a `Dismissible`'s dismissal, which settles through a threshold
policy instead of the nearest anchor: out past the side's threshold or on a fling toward it).
The extent is read when a contact goes down, through a `SubtreeAnchor` around the row. A rest
out is acted on after the frame that shows it and checked again then: a full swipe returns the
row to closed before its command runs (a command that panics or removes the row leaves no row
open), a dismissal collapses; a fling toward a side whose threshold is `1.0` settles back,
however far its spring carries the card. A
cancelled drag returns the row to the stop its contact found it on, replacing the settle the
cancellation started, so a cancel never dismisses or performs. What lies behind the content
(a dismissal's background, the uncovered edge's action buttons, fixed at the edge) is mounted
while that edge is uncovered and rebuilt only when the uncovered edge changes. The commands
are the row's `GestureAlternatives`: one custom action each, their keys while focus is in the
row (a Tab stop), and the single-pointer alternative; the drag's own slider is withheld. A
touch that goes down in the window's system-gesture strip (`swipe_edge_width` at either end
of the axis, from `MediaQuery`'s size) is refused by the drag's admission and left to the
operating system's edge swipe and a navigator's swipe back; a row never publishes a system
gesture exclusion. **Tests:** the `swipe_actions_*` rows of `nested_scroll_channel`, the
`dismissible::*` rows of `animation_and_visibility`, the matrix rows
`swipe_actions_with_visible_controls`, `swipe_actions_with_a_presented_menu` and
`swipe_actions_with_the_plain_context_menu`, and the anchored-leaf rows of flui-testing's
ownership table.

### Gesture release retains the painted position

Dismissible moves content through its `AnchoredDrag`'s layer-patched
translation; an offset listener rebuilds only when the uncovered side, and so
the background, changes. An owner-local event source snapshots `on_update`
payloads independently of build and delivers them through the existing
post-frame lane using the latest callback. Its configuration contains only
direction, threshold and extent data, and the offset listener retains a weak
route to that source; updates are accepted as the drag publishes its moves, so
a callback accepted before those moves runs first. Collapse remains a layout
phase with its own rebuilds. `dismissible_slides_without_rebuilding_per_frame`
uses public frame reports for drag and return frames on both axes and signs,
and verifies that update events continue on each moving frame.
`dismissal_updates_follow_owner_lifetime` queues several pointer updates before
one frame and verifies ordered delivery through writable event contexts,
callback replacement, cancellation on unmount, and accepted tail delivery
after a callback panic. Capture retirement during configuration replacement
follows lifecycle substitution; retirement by the last queued event follows
post-frame propagation. Neither path delivers updates to the removed actor.
The same table verifies the original failure, competing post-frame failures,
healthy tail delivery and fresh drag input after recovery.

Dismissible preserves the dragged side while a reverse release moves back
toward the origin: the drag stops at the card's extent, and the release
velocity seeds the scrollable's settle spring. `a_dismissible_release_keeps_finger_speed_on_any_width` measures
painted coordinates before and after release and the first frame velocity for
both axes and release directions under tight, loose and unbounded incoming
constraints. A contact going down reads the card's committed size through a
`SubtreeAnchor` before the drag moves, and the collapse starts from that size
after the frame the card came to rest out in. Build never queries the pipeline.
`a_dismissible_collapses_its_laid_out_size` verifies the initial painted collapse
extent and single completion delivery.

Resize samples enter that same owner post-frame lane directly from the collapse
controller listener. Build retains only completion debt; it cannot erase accepted
resize samples when completion arrives before the next build. Weak listener routes
avoid retaining the widget after disposal, and delivery resolves current callbacks.
`resize_delivery_keeps_accepted_ticks_before_completion` admits the anchor sample, one
sample that advances the collapse (the only resize) and completion without an intervening
build, verifies their order with a healthy or
panicking resize callback, checks replacement and unmount before delivery, and
checks that recovery does not repeat delivery.

## Overlay

### Overlay entry identity admission

Overlay entry identities come from one process `AtomicIdMint` (ADR-0313): it
admits the final nonzero identity once and then refuses construction
permanently, so an entry's removal authority and its consumer view key are
never shared with a later entry. `OverlayEntry::try_new` reports the refusal as
`IdExhausted` and drops the rejected builder before it returns;
`OverlayEntry::new` panics on it, naming `try_new`.

## Navigator and routes

### The navigator owns its frame clock, route identities and retirement order

The mounted navigator acquires its frame registry through `VsyncScope::maybe_of`
during lifecycle initialization and dependency changes. Each transition peer
publishes a weak callback to its route-owned `DrivenController`. The navigator
commits the clock and snapshots those callbacks before invoking them, outside
registry guards. A route withdraws its handle before rebinding and restores it
only if disposal has not superseded it. Unmount clears the clock even when an
external navigator handle retains the route state. Registry replacement keeps
the last sampled elapsed time, rather than restarting the transition.
`scope_replacement_moves_an_existing_route_without_restarting_it` pins progress
and withdrawal through a mounted navigator.

The same two hooks read the ambient `PageTransitions` slots into the navigator's
registry (ADR-0221). A modal route adopts the slot of its kind in `install`,
before its controller is built from the durations, with the builder's page chrome
(`back_gesture`, `barrier_color`), and only for what its
author left unset: an explicit `.transitions(…)` keeps the route out entirely,
an explicit duration, back gesture or barrier colour keeps its value. A
barrier colour fades in along the route's entrance and out along its exit, and
under an opaque page that has entered it paints nothing, as Flutter's overlay
skips a barrier entry beneath an opaque page. The adoption happens once, so a replaced
hook reaches routes installed later and never a running transition
(`a_replaced_hook_does_not_swap_a_running_transition`). `PageTransitions`
publishes its own slots merged over the enclosing scope's, so each kind
resolves to its nearest builder
(`each_route_kind_adopts_the_nearest_builder_of_its_kind`).

Navigation bindings hold the navigator's registry weakly. The navigator closes
the registry before retiring its history, so a closure installed by a modal
route or overlay entry cannot keep its route alive through the registry or
enqueue work for a navigator that is gone. A lookup through a closed registry
returns nothing and a mutation does nothing. Modal, transition and hero handles
that outlive the navigator keep only their own state; a transition handle does
not keep a modal page alive.

Route identities come from one process `AtomicIdMint` (ADR-0313) and never
wrap: once the integer maximum has been issued, allocation is refused
permanently, so a caught capacity failure cannot reissue an identity held by
history. A rejected route and its replacement result are destroyed by the
refusal's unwind (ADR-0281).

An admission reserves every identity it spends, route and overlay entry alike,
before its first observable side effect: a recorded Router page, a filled
binding slot, an inserted entry, a hero frozen as a placeholder. Batch
replacement reserves for every member before preparing any. Exhaustion
therefore fails the whole operation with nothing changed, and caller-owned
values carried across the reservation (a result, a predicate, a Router's
unseeded initial values) are destroyed on refusal. Spent reservations
are not returned.

Route, router, overlay, modal and hero owners withdraw each owned value from
shared state before dropping it, so no destructor runs under an internal borrow
or lock.
After the first destructor failure in a retirement the remaining values are
still destroyed, each under containment, and the first failure propagates; a
retirement during an incoming unwind destroys them too, and a destructor that
panics while the thread is already unwinding aborts, as in std
([ADR-0281](../../docs/adr/ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)).
Router parser inputs and partially built router clones are owned before any
user code runs, so a failure there destroys them under the same rule. A route result and the waker waiting for it are retired
separately. Tested by `delivered_route_results_remain_completed` and
`terminal_binding_authority_is_closed_before_route_retirement`.

### Route animation crossing

Route replacement preserves the displayed secondary animation until its current
and replacement sources actually cross. Only exactly equal values or an idle
replacement permit an immediate handoff; an absolute floating-point tolerance
would discard representable progress. The mounted Navigator case
`replacement_retains_near_zero_secondary_progress_until_crossing` observes the
old value, crossing and new source through the secondary animation handle.

### A caller's result that reaches no route is reported outside any guard

**Rule:** [ADR-0019](../../docs/adr/ADR-0019-navigator-routing-seam.md) §3 as
[ADR-0330](../../docs/adr/ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) §3
narrows it: a pop result is typed and stays on the owner thread. There are no
named routes (ADR-0330 §4): a page an application navigates to is a value of
its `Router`'s route type, and a value the page needs travels in that value.

**Choice:** every result a caller supplies is delivered to a route, handed back
(`PageHandle::maybe_pop_with`), or reported exactly once and dropped outside any guard. Its `Drop` is user code,
and user code that runs under the history borrow and re-enters the navigator
panics on a second borrow. `warn` when there was no route to deliver to; `error`
when a route received it and the type did not match its `Output`. An application's
handles pop a page of a
Router with a value of its declared type alone, so one nobody waits
for is dropped there, not reported.

The undelivered paths are not the edge cases a reader expects: an empty stack,
a top mid-exit-transition, a target already completed, an id belonging to
another navigator, an unmounted handle, a user `Route::did_pop` returning
`false`, the testing `NavigatorHandle::maybe_pop_with` under a `PopScope` veto
(which reports *handled*
while discarding), and `maybe_pop` on a lone route. That last one is the
commonest stack shape: a lone present route's disposition is `Bubble`
(`RoutePopDisposition`, from `pop_disposition_of_top`), so the bottom-most route
bubbles by design. A result displaced from an entry that
already carried one is armed for in `arm_pop` and believed unreachable, because
every arming site flushes inside the same locked section.

**Ordering.** An operation's own observations reach observers before anything
a re-entrant *drop* triggers: a `pop_with` whose payload's `Drop` pops again is
observed as `didPop(target)` then `didPop(middle)`. So every flush driver
applies the outcome first and reports second. It does not cover a navigation
issued from a `PopScope` callback, which "A `PopScope` callback runs before the
observers" records.

**Tests:** `every_operation_that_cannot_deliver_a_result_reports_it` and
`a_mismatched_pop_result_is_reported_and_dropped_outside_the_history_lock`
(`tests/navigator_public.rs`).

### A `PopScope` callback runs before the observers, and may navigate, so an effect can be observed before its cause

**Rule:** ADR-0019 §1 (the history flush).

**Choice:** `apply` runs step 0 — everything the flush owes user
code, including deferred `PopScope` effects — before step 1 delivers to observers.
So a `PopScope` callback runs **before** `NavigatorObserver.didPop`.

A `PopScope<T>` hears the value the page leaves with, lent as `&T` (ADR-0443
§6), before the page's result completes. The scopes of one pop are the leaving
route's, and, for a shell that leaves with its run's last entry, those of the
pages its `Outlet`s show, innermost first; a refusal of the shell's reaches both
too. A `go` that takes a whole run off tells the scopes of every page of the run, from
the top one down, then the shell's. No page stands for a slot of `Branches`, so the Router
tells the scopes in the slots an edit pops from a branched run that stays, as it syncs that run
(`RunRecord::left_slots`); a slot another takes the place of hears nothing, as any page a `go`
replaces. Each runs under
one `FirstPanic`, so a scope that panics keeps neither the next one nor the
result from its turn. A scope of another type than its page returns hears no
value and is logged as it mounts; its veto holds. Pinned by `tests/pop_scope.rs`.

A page's scopes hear one pop at a time (`navigator/maybe_pop.rs`). While they
do, the page is marked, and what a callback does to that page waits or is
refused: a pop of it leaves at once and is told, and its result completed, when
the scopes have returned; `maybe_pop` answers `false` and `maybe_pop_with`
`Busy`. A refusal is told by the one who asked, after `mutate` released the
history, with the value lent; a panic of its callbacks comes back beside the
value from `maybe_pop_with` and unwinds from `maybe_pop`. Pinned by
`tests/pop_scope/maybe_pop_with.rs`.

**Re-entrancy is permitted.** Refusing a synchronous navigation from inside the
callback would mean never having to sequence the interleaving; FLUI permits it,
deliberately, and the permission exists because refusing re-entrancy is what
produced a fan-out deadlock here. **The inversion is the price of that.** A
`PopScope` callback that navigates is observed before the pop that invoked it:

```
["push(RouteId(3), prev=Some(RouteId(1)))",
 "pop(RouteId(2),  prev=Some(RouteId(1)))"]
```

**Why not restore the refusal.** A debug-lock equivalent would revert a
restriction removed on purpose; refusing re-entrancy is the easier prohibition,
and this design sequences the interleaving instead.

**Replacement test:** a `PopScope` callback that navigates, permitted and observed
before the pop that caused it; swapping step 0 and step 1 would yield `[pop, push]`.
**Unasserted:** no test pins this.

### A push's entrance-transition future is awaited outside the flush that installed it

**Rule:** a flush-timing constraint governs the local placement, so the decision
belongs here; [ADR-0064](../../docs/adr/ADR-0064-animation-completion-is-one-controller-resolved-future.md)
records the cross-crate design this decision consumes.

**Choice:** `PushCompletion::Animating(AnimationRunFuture)` carries the future
`AnimationController::forward()` (or an equivalent run-starting call) returns,
but the continuation that awaits it is registered from `NavigatorShared::apply`
— after the flush that produced the entry has released the history borrow —
never from inside `RouteEntry::handle_push` itself. `RouteHistory::flush()`
re-drains any `RouteCommand`s a route raised between its own passes, so a
continuation registered mid-flush on an already-resolved future (a
zero-duration push, or one canceled before the flush even returns) would
settle within that same flush rather than on the next one. The continuation itself may only
push `RouteCommand::PushCompleted(id)` onto the `Send` route-command queue and
schedule the Navigator's rebuild through `NavigatorShared::settle_wake`, read
at the moment the continuation fires rather than captured at registration:
`NavigatorHandle::push` flushes immediately, so a route pushed before the
Navigator mounts registers its continuation while that slot is still empty,
and only a later mount fills it. Cancellation settles the entry exactly like
completion — there is no separate "the push was canceled" state at this
layer, only whichever lifecycle state the entry has moved to by the time the
queued command is drained.

### Route keyboard focus belongs to `ModalRoute`; `SimpleRoute` has none

**Choice:** the focus rules of a navigator live on `ModalRoute` (`PageRoute`, `PopupRoute`),
whose page sits in a `FocusScope`. Only the current route's scope admits focus: on a top
change the navigator enables the new top, activates it, then disables every other modal
route's scope, so a key never reaches the page a push covers or the page a pop is removing.
Tab goes on from the last control of a `PageRoute` to what is around its navigator
(`TraversalEdgeBehavior::ParentScope`), so a shell's tab bar is reached from its page; a
`PopupRoute` keeps it inside (`ClosedLoop`).
A navigator's first route takes no focus (the first Tab enters it). A route's first entry
is a provisional focus, which an `autofocus` control in its page replaces until the user
moves the focus; returning to a route restores the focus it had and that is final, so a
late `autofocus` does not take it back. The route's key actions answer `BackIntent` (pop, declined
at the bottom of the stack) and, for a dismissible barrier, `DismissIntent`, so Escape never
pops a page. Under the Android, iOS and macOS conventions a popup's dismissible barrier is also one
semantics node, a button named by the localized "Dismiss" ("Dismiss menu" for a menu), read after
the page (the page carries a reading rank, the barrier none), whose click is the barrier's tap. The
name is resolved where the barrier is built, from the localizations above the navigator, so a route
holds which string to read and no string. The barrier's tap pops its own route through the route's
`PageHandle`, which refuses while another route is on top and once the route has popped, so neither
a covered barrier nor a leaving one pops another route. From its pop on, a dismissible barrier
publishes no node (`TransitionHandle::is_active`, the edge Flutter's barrier reads as
`isForwardOrCompleted`), where Flutter 3.50.1 keeps the node with its label and drops only its
pointer actions; unlike Flutter's, it keeps absorbing pointers until the route is removed. Elsewhere Escape is the screen reader's way
out and the barrier publishes nothing. A tap on a barrier that is not dismissible plays the system's alert (`SoundCapability`) until the route pops, unless an opaque page covers it. The route keys sit around the route's scope, not inside it, so they answer with the focus on
the scope itself, as it is on a page with nothing focusable (an `ErrorView` in place of a page
whose build failed). `SimpleRoute` is the instant, scope-less bootstrap route: it has no scope to
disable or restore, so none of this applies to it, and an app that wants keyboard
navigation across screens uses `PageRoute`. Giving it a scope would make it a second
`ModalRoute` without a barrier or animation. For that reason `WidgetsApp` seeds its home
as a `PageRoute`, as the router form's pages are: a menu or a dialog popped off the home
page gives the focus back to the element that opened it
(`escape_and_an_outside_tap_close_the_menu_and_restore_focus`, its app-home rows). **Tests:**
`tests/keyboard_focus/routes.rs` (`first_tab_enters_the_current_route`,
`push_moves_focus_into_the_new_route`, `pop_restores_the_opening_element`,
`late_autofocus_does_not_override_the_restored_focus`,
`keys_during_transition_reach_only_the_top_route`, `back_keys_pop_only_the_current_page`).

## Router

### The `Router` is derived from the route type, and reached from the build context

**Choice:** `Router<R>` (`src/router/`, ADR-0330, ADR-0548) needs only `R: Routable`
(`to_path`, `from_path`, a provided `back_stack`, and the hidden `__from_ref`,
`__nest_site`, `__is_root_route`, `__same_page`, `__back_stack_canonical` and
`__is_catch_all`, which the derive writes and a hand-written impl leaves at
their defaults) and keeps its stack
of `R` itself; the parser and delegate are the route type. The page per value
in no run (below) is a `PageRoute<()>` named with the value's path, on a
`Navigator` the router builds, so transitions, heroes and `PopScope` are
unchanged. The router's build places a private inherited `RouterScope<R>` above
that navigator, and
`Router::<R>::of(&dyn BuildContext)` resolves the **nearest** `Router<R>` through
it with a dependency, Flutter's `GoRouter.of(context)`; a lifecycle context
upcasts to a build context, so a state resolves it the same way. A handle
mutation made while the UI runtime builds answers `RouterError::DuringBuild`
and changes nothing (ADR-0074 §5.2). The page builder and transitions are shared
with every page, so a parent rebuild reaches the pages already on the stack; a
transition duration is fixed when a page is placed, because the page's
animation controller is made with it.

**Pinned by:** `router_of_resolves_the_nearest_router_from_build`,
`a_mutation_from_build_is_refused` and `a_transition_tick_rebuilds_neither_page`
(a new router view builds the pages already on the stack again; a push, a pop
and a tick do not). A handle with no `Router` above it answering `NoRouter` and a
hand-written `Routable` round trip: **Unasserted:** no test pins this.

The outermost Router of a presentation owns its URL (ADR-0330 §5). In
`create_state` it registers a `UrlOwner` into the presentation's slot, which
it reads with `LifecycleContext::url_owner`, unless `PageHandle::of` finds a
page around it: a Router nested in a page registers nothing, and no scope of
its own marks the pages. `UiRuntime::navigate` reaches it through
the slot: `Push` and `Replace` parse with `from_path`, `Go` opens
`back_stack` as `go` does, and a path that does not parse is reported to the
`on_unknown` hook, cloned out of its cell and called with nothing borrowed,
then refused as `NoMatch`; the Router lets go of the hook when it unmounts. A
`Pop` goes through the navigator's `maybe_pop`, so a `PopScope` veto keeps the
page. Every handle edit holds an `Editing` count on the
shared state for its whole commit, observers and route clones included, so an
intent that arrives inside one is `Busy`, as is one during a build; an intent
holds its own count from before it parses its path to its commit. A URL the
platform opens reaches it the same way: `UiRuntime::open_url` hands it an
admitted URL's path as a `Go`. A URL opened before the first frame is
held in the slot, and the Router that registers first takes it in
`create_state` and opens on its `back_stack`; a location no route matches
keeps the restored stack or the floor's and reaches `on_unknown` from a post-frame callback,
where the hook may navigate. The first frame that builds a tree drops a
location nobody took.

**Pinned by:** the `url_owner::` rows of `router_and_widgets_app`
(`tests/url_owner.rs`), through `HeadlessHost::navigate` and
`HeadlessHost::open_url`.

A mounted `NavigationBlocker<R>` registers with the Router core of the nearest
`Router<R>` (`src/router/blocker.rs`, `RouterShared::check_blockers`) and leaves
it in `dispose` or `Drop`. It is asked of every edit but `recheck`, and but one that would take
a last page and takes nothing, while its
page is current, popups aside,
and in no hidden subtree, before the guard and before a page is built; an edit it
blocks answers `RouterError::Blocked` and moves nothing. The predicates and
`on_blocked` run with nothing borrowed, so the edit reads the stack again after
them. A pop a navigator makes asks it through `PageStack::blocks_pop_into`, after the
scopes of the page: a `PopScope` that refuses ends the Back first. A
`PopScope` speaks for its page and hears its pops; it holds no edit of a
`RouterHandle`.

**Pinned by:** `a_scope_a_blocker_and_the_guard_refuse_in_that_order` and the
blocker's cases of `tests/router_nextgen.rs`.

### A nested route is a run of the one stack, shown by an `Outlet`

**Choice:** the outermost Router owns the only stack (ADR-0443 §2). Each
entry carries an `EntryKey` and the `RunKey`s of the runs that hold it
(`src/router/run.rs`), minted by the Router's `IdMint`s: a run is a maximal
sequence of consecutive entries of one `#[nest]` variant with equal prefix
parameters, so two equal values are two entries and two equal runs are two runs.
The parameters are compared by their `==` (ADR-0578), as `go` compares pages, and nothing is
printed. An entry added next to a run of its variant and prefix takes that
run's key; one that starts a run mints a key and a `RunRecord` (its depth,
the `Outlet` that shows it and the `Outlet`s waiting for it), recorded when the edit commits.
The Router's state owns the one map of what each page shows,
`pages: RouteId -> Shown` (`Entry(EntryKey)` or `Shell(RunKey)`), for its own
navigator and every `Outlet`'s; an `Outlet` holds its navigator, its page
function and its transitions and no copy of the stack.

A run whose child type has `#[nest]` variants holds runs of its own: an entry
carries one `RunKey` per level, outermost first, and the navigator at depth `d`
shows its page at that depth, the shell of its run there or the entry itself.
The levels meet through `src/router/level.rs`: an entry's value crosses them
erased, each `NestLevel` is the `LevelHost` of the level below it, and the
Router answers them by `RunKey`, so no code names two levels' types beyond a
parent and its child.

A `#[nest("/prefix", branches)]` run is of one branch of its child at a time
(ADR-0443 §4, `src/router/parked.rs`). The Router's state owns the entries of
the others, `parked`, each under its branched run's `RunKey`, with the keys
and the runs they had on the stack. An edit computes the stack it makes with
the entries of both branches and takes out those that another branch hides
before it builds a page, so a page that fails to build parks nothing; the commit then
drops what is parked for the branch it shows and for a run that left. An
entry's `RunRecord` and awaited result stay while it is parked. The runs
inside a parked run may be branched and have parked runs of their own: those
are held by the entries of the outer one, and leave with them. No Back and no
pop takes a parked entry; a page `Branches` keeps for one answers `can_pop` as it
will once its branch is shown, and `dismiss` takes its entry out; a handle of a
parked run reads its entries and refuses edits as `NotCurrent`.

`Branches` takes a branched run as an `Outlet` does (`src/router/registration.rs`)
with no navigator (`RunPlacement::places_slots`). It mounts a slot for each run
one level inside, on the stack or parked (`src/router/slots.rs`), and shows that
of the top entry. A sync compares the slots with those it was last built from
and asks for a build when they differ. A slot's shell keeps its state for as long
as its run's `RunRecord` stands: one that route code dropped and an edit then
kept has a new `RecordId`, and mounts again, since the `Outlet` registered in the
old record is in none. The navigators of parked runs are mounted here, so a sync
brings those into step too. No page stands for a slot, so a pop that leaves the
upper of two shells of one branch is `pop_slot`, and `is_shown_on_top` asks the
Router whether a page is in a slot out of sight. The `PopScope`s in a slot's shell
register with a part of the enclosing page (`PopEntryRegistry::part`), which that
page asks and tells while the slot is shown and `pop_slot` when it leaves alone.
A sync that shows or hides a slot builds the entries of its pages again, so a
page reads its `is_current` and `can_pop` anew.
A slot remembers its focus (`src/interaction/slot_focus.rs`, which `CupertinoTabScaffold`
uses for its tabs): one that had it as it was hidden takes it back as it is shown, unless
something outside the slots has it. Its scope, as that of each page, lets Tab go on to
what is around it.
**Pinned by:** `tests/branches.rs`, `tests/branches/kept.rs`, `tests/branches/focus.rs`.

The outer navigator places one page per entry in no run and one shell per
run, built from the run's bottom entry by the Router's page function under a
crate-private inherited `RunScope`. An `Outlet<C>` registers for the run of
the nearest `RunScope` in `init_state`, and again in
`did_change_dependencies` when the scope names another run; the build that
mounts the `Outlet`'s navigator seeds one page per entry of the run on it, from
the entries as they are then, so a deep link opens the shell and its run in one
frame, and
an edit made before that build moves entries alone. An `Outlet` of
another child type or under no shell shows nothing and is reported once
with `tracing::error!`; so is a shell that mounts no `Outlet` at all by the end of the
frame that first lays it out (a covered shell is not laid out, and a
`LayoutBuilder` in it has built nothing), whose run stays on the stack. A second `Outlet` for a run shows nothing and waits
in the run's record: when the `Outlet` that shows the run leaves, the run
passes to the newest one still mounted, whose next build mounts its navigator.

An edit builds every page it adds first, then commits the entries, then
brings each navigator to what they say it shows (`src/router/placement.rs`):
user code that panics while a page is built (a route's `Clone`, `to_path` or
label) leaves the stack and the pages as they were, though the popups `replace`
and `go` pop first are gone. A page's scope or a popup's that panics as it
leaves cuts the sync of its navigator and of those after it short: each stays
marked `Follows::Behind`. The next edit, a `go` to the same location
included, ends them all, and a system Back that takes such a page off does no
more. What an edit retires (entries, runs, the results no page completes)
runs user code too: it drops after the navigators follow, or in the unwind of
a sync that was cut short. A scope may also navigate as its page
leaves: the sync reads the entries again after each page. The pages shared
from the bottom stay, one added on top is pushed, a replaced top page is
replaced, pages above the shared part pop, and any other change replaces the
tail. A push that continues runs of the top entry is a page of the innermost
one's `Outlet`, and the shells stay; the popups above them are popped first. A replacement
continues the run of the entry below the one it replaces, so a replaced
bottom entry takes its shell with it. A pop a navigator makes reaches the
stack through the Router's observer on that navigator: an `Entry` page
forgets its entry, a `Shell` page every entry of its run. A Router pop takes
a popup before the run's top entry: one on the outer navigator, then one on an
`Outlet`'s, outermost first. A Back
descends into the `Outlet`'s navigator as into any navigator built in a
page, so it pops the run's top entry first and the shell with the run's
last. A page on a navigator built in another page is current only while
that page is current, up to the outermost navigator, so a page of a covered
run does not pop itself.

**Pinned by:** `tests/outlet.rs`:
`a_run_shows_one_shell_on_the_outer_navigator_and_its_entries_in_the_outlet`,
`pushing_a_value_that_continues_the_top_run_adds_an_inner_page`,
`pushing_another_variant_starts_a_new_outer_page`,
`two_runs_with_equal_bottoms_are_two_runs`,
`a_deep_link_opens_the_shell_and_the_inner_pages_in_one_frame`,
`popping_an_inner_page_forgets_its_entry`,
`a_router_pop_takes_the_runs_top_entry_and_keeps_the_shell`,
`a_router_pop_takes_a_popup_on_the_outlets_navigator_first`,
`back_pops_the_run_top_entry`, `a_page_of_a_covered_run_does_not_pop_itself`,
`a_push_into_a_run_dismisses_the_popups_above_its_shell`,
`replacing_an_inner_entry_keeps_the_shell`,
`replacing_the_top_run_with_a_value_of_the_run_below_joins_it`,
`replacing_a_runs_bottom_entry_replaces_its_shell`,
`a_go_that_leaves_a_run_moves_both_navigators`,
`a_go_whose_page_fails_to_build_changes_nothing`,
`a_push_into_a_run_no_outlet_placed_yet_resolves_to_its_value`,
`a_run_left_while_its_outlet_is_mounted_starts_again_with_a_new_one`,
`an_outlet_takes_a_new_page_function_to_its_pages`,
`an_outlet_remounted_places_its_run`,
`an_outlet_replaced_in_one_build_keeps_its_run_shown`,
`a_run_handed_over_while_a_page_fails_to_build_is_whole_after_the_next_edit`,
`a_go_whose_route_navigates_while_its_page_is_built_keeps_its_run_shown`,
`a_push_whose_route_leaves_the_run_while_its_page_is_built_starts_a_run`,
`a_page_of_a_run_builds_again_when_its_shell_is_uncovered`,
`a_second_outlet_for_one_run_shows_nothing`,
`an_outlet_under_no_shell_shows_nothing`,
`an_outlet_of_another_child_type_shows_nothing`,
`an_edit_before_a_waiting_outlet_mounts_moves_the_runs_entries`,
`a_shell_that_mounts_no_outlet_is_reported_once`,
`a_covered_shell_is_asked_for_its_outlet_once_uncovered`,
`an_outlet_whose_page_fails_to_build_hands_its_run_back`,
`an_outlet_moved_to_another_shell_shows_that_run_alone`,
`a_popup_that_navigates_as_an_edit_dismisses_it_is_followed`,
`a_push_whose_route_opens_an_equal_run_while_its_page_is_built_joins_it`,
`perf_a_nested_push_allocates_no_more_than_a_flat_push`; and, for the levels
below the first, every test of `tests/run_depth.rs`.

### A run's handle edits that run through the outer Router

**Choice:** `RouterHandle<R>` holds an `Rc<dyn StackCore<R>>`
(`src/router/stack_core.rs`), so one type serves both levels (ADR-0443 §2).
The Router's own core is `RouterShared<R>`; a run's is the `NestLevel` its
`#[nest]` variant builds, the same object the run's `Outlet` registers with.
A shell page is built under two scopes, `RunScope` for the `Outlet` and
`RouterScope<C>` for `Router::<C>::of`, so the shell's own controls and every
page of the run resolve the run's handle.

A run's core keeps no stack. It reads the entries its `RunKey` holds, and an
edit wraps the child in the run's variant with the run's prefix parameters
and runs the outer Router's edit `within` the run (`src/router/edit.rs`): one
`Editing` span, one announcement, one commit. Within a run a value
stays in it whatever is replaced, so a replaced bottom entry keeps the shell
page, and `ShellRoute` reads the bottom from the stack at each build, so an
outer edit that moves it reaches the shell too; the outer Router's `replace`
of a bottom entry starts a run, as before. A run that does not hold the top
entry answers `NotCurrent`, checked again after each point that ran user
code, and one that has left answers `Disposed`, its reads the route its shell
was last built from. A run's listener is the outer Router's, filtered by the
keys of the run's entries.

**Rejected:** a `RouterHandle` generic over its outer route type, which every
page of a nested flow would have to name; and one that pushes a value over the
entry above the run, which would open a page of a flow the user has left.

**Pinned by:** `tests/nested_router.rs`:
`a_nested_handle_edits_its_own_run`,
`a_nested_push_delivers_its_pages_result`,
`a_nested_handle_under_another_entry_is_not_current`,
`two_nests_of_one_child_type_edit_their_own_runs`,
`a_replaced_bottom_entry_keeps_its_shell_which_follows_it`,
`a_nested_go_reconciles_its_run_alone`,
`popping_a_runs_last_entry_takes_its_shell`,
`a_run_opened_again_is_not_the_one_a_handle_names`,
`a_nested_edit_dismisses_the_popup_above_its_shell`,
`a_nested_edit_whose_popup_covers_the_run_moves_nothing_more`,
`a_nested_go_that_leaves_the_bottom_entry_keeps_its_shell_which_follows_it`,
`a_run_brought_back_under_a_new_shell_is_followed_by_that_shell`,
`a_shell_follows_the_bottom_an_edit_made_across_another_leaves`,
`a_pop_whose_catch_up_covers_the_run_moves_nothing_more`,
`a_nested_edit_from_build_is_refused`,
`an_edit_whose_route_covers_the_run_moves_nothing_more` and
`a_nested_handles_listener_hears_of_its_run_alone`.

### A page of a run goes back through the Router's stack, not its navigator's

**Choice:** a navigator knows its own routes alone, so what lies below its
bottom page, and above the page an `Outlet` is built in, is the Router's to
answer. The Router implements the crate-private `PageStack`
(`src/navigator/page_stack.rs`, `src/router/page_stack.rs`) and sets itself,
weakly, on the outer navigator and on the navigator of each `Outlet` that
shows a run. `PageHandle::can_pop`, `maybe_pop`, `pop` and `pop_with` ask it
first for a route it placed; a popup stays its navigator's own.

A page stands for its entry, a shell page for every entry of its run
(ADR-0443 §2). `can_pop` is whether an entry lies below the topmost one the
page stands for. A pop acts while that one is the top of the stack and takes
it alone, on the navigator that shows it, so the shell leaves with its run's
last entry. A navigator runs the scopes of a page it pops before the Router
hears of the pop, and such a scope may pop again, so a pop first forgets the
entries whose pages have left. `maybe_pop` asks the scopes of the entry's page
first and those of the shell for the last entry. A system Back does the same:
where the page on top of a navigator is not the top entry's own (a shell whose
`Outlet` is hidden, an entry not placed yet), the Router pops in its place. A
swipe over a page is admitted, at its start and at its release, while the page
stands for one entry and the page inside its `Outlet` lets it leave; at its
release no popup may cover the page either, on any navigator; a release
refused then settles the page back. When a run at the bottom of the stack gains its
second entry or loses it, the pages that show its shells build again, since the shell's back
button follows an entry its own navigator never hears of.

**Rejected:** a count of local-history entries kept on the shell's route: a
second copy of the run's length, stale after any edit that forgets it.

**Pinned by:** `tests/run_back.rs`:
`the_runs_bottom_page_can_pop_when_back_would_pop_the_shell`,
`each_way_back_takes_one_entry_and_the_shell_with_the_last`,
`a_scope_of_the_shell_refuses_the_back_that_would_take_the_shell`,
`a_result_of_the_run_is_delivered_by_a_pop_of_its_page_and_of_its_shell`,
`an_entry_no_outlet_placed_goes_back_alone`,
`a_page_pops_from_the_scope_of_the_page_that_leaves_above_it`,
`a_run_pops_one_entry_from_the_scope_of_the_page_that_leaves_above_it`,
`a_run_whose_outlet_is_hidden_goes_back_one_entry_at_a_time`,
`a_back_asks_the_scope_of_a_page_whose_outlet_is_hidden`,
`the_window_handles_a_back_while_a_run_that_is_the_whole_stack_has_two_entries`,
`a_swipe_over_a_shell_whose_last_page_refuses_takes_nothing`,
`a_swipe_whose_shell_gains_an_entry_settles_back`,
`a_pop_of_the_runs_bottom_page_takes_an_entry_of_its_own_history_first`,
`an_entry_of_the_shells_own_history_waits_for_the_runs_last_page` and
`a_swipe_takes_one_entry_wherever_it_starts`.

### A page reaches its own route through `PageHandle`, and pushes only pageless popups

**Choice:** every page on a Router's stack has a path (ADR-0330 §2), and only
the Router places, replaces or seeds pages. Every modal route's overlay entry
places a crate-private inherited `PageScope` above its barrier and page, so
`PageHandle::of(ctx)` in the page, its builders or anything below them names
that route, Flutter's `ModalRoute.of(context)`. The handle is bound to its
route id, not to the top of the stack: `maybe_pop`, `pop` and `pop_with` act
only while their route is current, so a callback that fires after a popup
covered its page does not pop the popup. `can_pop` is, for a route no Router placed, whether a present one
sits below the handle's and popping would not take a Router's last page.
`push_popup` pushes a `PopupRoute` on the route's navigator, or, from a page
on an `Outlet`'s navigator, on the Router's outer one, above the shell: the
barrier covers what the shell draws beside the `Outlet`, and the rules that a
popup covers the page, goes first and leaves with an edit are those of any
popup over an outer page. The popup is built there, so the run's `Router::<C>::of` does not reach it;
local `InheritedTheme` overrides active where `PageHandle::of` was called
(including themes wrapped around the shell page) are captured into
`CapturedThemes` (`navigator/inherited_theme.rs`) and replayed around the
popup, while themes mounted above the popup-hosting navigator remain live across
`CapturedThemes::boundary` (ADR-0548 §4). Popup and context menus stay on the nearest
navigator, whose overlay they are placed in, as Flutter's `showMenu` does by
default. While the UI runtime builds, once the route has left its
navigator, and once its run has left the stack though its shell still runs its
exit, `push_popup` disposes the popup unpushed and answers `PageError`.

A `PageHandle` and a `RouterHandle` hold the navigator weakly; the `Router`'s
state is the one strong owner beside the `Navigator` view it builds. The
navigator's history holds each popup route, and a popup's builder that
captures the handle of the page under it is the form ADR-0330 §3 teaches, so
a strong handle would make a cycle that outlives the unmount. Once the
navigator is gone, the page handle answers `PageError::Gone` and the router
handle `RouterError::Disposed`.

The navigator a Router builds is *addressed*: a plain `push` admits only routes
whose binding slot a framework `TransitionRoute` marked
`TransitionGroup::Default` — `PopupRoute` — and refuses `PageRoute`,
`SimpleRoute` and every third-party route. The doors that replace, sweep or
seed (`push_replacement[_with]`, `push_and_remove_until`, `seed_initial`)
refuse every route, a popup included, because what they remove or place
beneath belongs to the Router. They cannot return a `Result` without a public
signature change, so a refusal disposes the route unpushed, returns a
`RouteResult` already complete with `None`, logs `tracing::error!` with the
reason, and fails a `debug_assert!`. Every pop the navigator makes — a
`PageHandle`'s, a back gesture's, a barrier's — reaches the Router's stack
through an internal `NavigatorObserver`, so the location follows it.

**Pinned by:** `popup_routes_are_admitted_and_leave_the_location_alone`,
`page_handle_pops_only_its_own_route`, `page_handle_can_pop_follows_the_route_below`,
`a_popup_pushed_from_a_page_resolves_to_its_value`,
`an_app_dropped_with_a_popup_open_frees_its_builder` and `tests/run_popups.rs`:
`a_popup_of_a_page_in_an_outlet_covers_the_bar_of_the_shell`,
`a_popup_of_a_popup_on_the_outlets_navigator_goes_above_the_shell`,
`each_way_back_takes_the_popup_and_leaves_the_stack`,
`an_edit_that_moves_an_entry_takes_the_popup_with_it`,
`the_field_a_popup_took_the_focus_from_has_it_again_once_it_closes`,
`a_page_that_left_its_outlet_opens_no_popup`,
`a_page_whose_run_left_opens_no_popup_while_the_shell_goes` and
`a_swipe_released_under_a_popup_settles_the_page_back`. A `PageRoute` pushed
through the facade refused as not addressable, and the doors that remove or
seed refusing even a popup: **Unasserted:** no test pins this.

### A Router never pops or removes its last page

**Choice:** a Router with a location keeps one. The navigator records the pages
the Router places, and no pop or removal takes the last present one, whether
it is on top or beneath a popup: `RouterHandle::pop` answers `Ok(false)`, the
facade's `pop`, `pop_with` and `remove_route[_with]` answer `false`,
`maybe_pop` bubbles (as a lone route does), and `pop_until` stops
there, all with the stack unchanged. A top page that handles the pop itself
(a local-history entry) still pops, since that removes no page. A run's handle
follows the same rule over the whole stack: its last entry pops with its
shell, and at the Router's last page its `pop` answers `Ok(false)`.

**Pinned by:** `router_never_pops_its_last_page` (the handle's `pop`, and the
facade's `pop` and `pop_with`). `pop_until` stopping at the last page, and the
last page beneath a popup surviving removal and pops: **Unasserted:** no test
pins this.

### A Back descends from one root to the Router that takes it

**Choice:** a navigator built under no page registers as its presentation's
Back root with the `UrlOwnerSlot` (ADR-0443 §3): the navigator of the Router
that owns the URL, or the home navigator of `WidgetsApp::new(home)`. Every
other navigator places itself in the host list of the page it is built under
(`navigator/back_root.rs`, `BackStacks`), and both are decided again in
`did_change_dependencies`. A Back, from the slot, from `BackIntent` or from
`NavigationOp::Pop`, goes to the slot's root and descends from it: of the
inner navigators of its top page whose pages their Router still holds and that no hidden scope covers
(`interaction/hidden_scope.rs`, installed by `IndexedStack` over each child,
by `Offstage` and by `Visibility` with `maintain_size`), the one whose subtree
holds the focus goes first, then the rest by activation stamp, latest first.
A stamp is drawn from the root's `IdMint` when a navigator takes a new place,
is shown again, gains focus inside its subtree or receives a pointer down in
it (a translucent `Listener` around a Router's navigator, outside the gesture
arena), so mount order settles two navigators no one touched. The first
navigator reached that pops or refuses takes the Back; with none, the level
pops its own top page. The focus test needs the node a Router places around its
navigator: a bare `Navigator` in a page, which no application builds
(ADR-0330 §4), is ordered by its stamp alone.

**Pinned by:** `back_enters_the_focused_local_router_of_two`,
`back_without_focus_enters_the_last_activated_local_router`,
`back_before_any_activation_enters_the_last_mounted_local_router`,
`back_never_enters_a_local_router_kept_offstage`,
`back_never_enters_a_local_router_visibility_hides`,
`back_never_enters_a_local_router_in_an_unselected_tab`,
`selecting_a_tab_activates_its_local_router`,
`a_home_app_takes_back_through_its_root_navigator`,
`a_home_navigator_moved_by_the_app_builder_stays_the_back_root` and
`a_second_back_root_waits_until_the_first_leaves` (`tests/back_root.rs`).

### `go` reconciles by common prefix and updates `__same_page` queries in place

**Choice:** `RouterHandle::go(location)` derives the new stack with
`Routable::back_stack` (canonicalizing `#[redirect]` targets, skipping
`:..catchall` prefixes, truncating at `root`, and deduplicating `__same_page`
prefixes, ADR-0548 §1) and keeps the longest common prefix with the current
stack (compared with `PartialEq`). Above that prefix, kept entries that match
their target counterpart by `Routable::__same_page` (differing only in
`#[query]` fields, verified by `EntryKey`) update their route value and bump
their `revision` in place, rebuilding the outer navigator and every enclosing
shell `Outlet` navigator without remounting or running transitions (ADR-0548
§2); when entries are also added or removed, those updated `(route, revision)`
entries commit atomically with the switch after `prepare` and `require_current`
succeed. A new stack that is a prefix of the current one pops back to it with
exit transitions; otherwise the pages above the kept prefix are removed and the
new pages are placed in one flush, the ones beneath the new top entering
quietly (`RouteLifecycle::Add`) and only the new top running its entrance. When
the full path does not match, `go` and `Router::from_location` report
`RouteParseError::NoMatch` and change nothing, rather than falling back to a
default route.

`NavigationBlocker<R>` (`router/blocker.rs`, ADR-0548 §3) complements
`Router::guard` and `PopScope` at the mounted-widget level: any number of
blockers may register on `RouterShared` (directly or through a `NestLevel`),
evaluating `BlockedNavigation` predicates for active non-hidden pages across
`push`, `replace`, `go`, `pop`, `PageHandle` pops/dismissals, System Back, and
back gestures, and running `on_blocked(&mut EventContext<'_>, &BlockedNavigation<'_>)`
outside all borrows. `RouterHandle::watch` subscribes build contexts to a
synchronous `Signal<u64>` tracked against `signal_told`, driving
`RouteLink::is_active` and `AdaptiveRouterScene`.

**Pinned by:** `router_opens_at_a_location_with_its_back_stack` (the matching
prefix chain beneath an opened location, across the gap `/note`, and
`Router::from_location` reporting `RouteParseError::NoMatch` for a path that
does not match in full). `go` reconciling only the diverging tail, adding the
new back stack beneath the new top, and leaving the stack alone for an unknown
location: **Unasserted:** no test pins this.

### A Router opens on a link, a restored stack or its floor

**Choice:** a Router keeps the value `Router::new` takes, its floor, apart
from the stack it opens with (ADR-0443 §5). It opens on the stack of the link
that launched the application, else on the one `Router::restore` was given,
else on the floor with the pages below it that `Routable::back_stack` derives
from its path. The top is the application's own floor value, since it may hold
what its path does not print; a floor whose path does not parse back to it
opens alone.

A restored stack brings the parked runs of its branched runs
(`src/router/restore.rs`). `attach` checks one against its parent, the stack or
the parked run it is inside, before it is kept: what it names is untrusted
input. Each route carries its index in the restored sequence through the guard
(`OpeningRoute`). `admit_parked` (`src/router/opening.rs`) then asks the guard
about each parked run, before any page is built, since `Branches` builds the
pages of the branches it hides, and cuts it as `recheck` does. `park_opening`
holds what is left under the `RunKey` its branched run has now, found by any
entry of that run still there. A run whose branched run lost every entry is
dropped, and all of them when the guard redirects the stack.

A run that starts at an entry the one below it continues, which a page dismissed
from between two runs leaves, is named by a `RunStart`: `LevelRoutes`
(`src/router/level_routes.rs`) compares the `RunKey`s of neighbours as it reads a
level, and each `OpeningRoute` carries its start through the guard to `runs_for`,
which mints new runs from that depth on. `hidden_in` and `branched_run` read the
starts too, so two such runs may show two branches.

**Pinned by:** the rows `a_floor_opens_with_the_pages_its_path_derives`,
`a_floor_its_path_does_not_parse_back_to_opens_alone` and
`an_empty_restore_changes_nothing` (`tests/router.rs`), and
`a_cold_url_replaces_a_restored_stack` (`tests/url_owner.rs`), of
`router_and_widgets_app`. Parked runs: `parked_runs_restore`,
`parked_runs_inside_a_parked_run_restore`,
`a_restored_parked_run_is_refused_by_kind`,
`a_parked_run_fits_the_runs_the_router_opens_on`,
`a_restored_parked_run_is_cut_before_a_page_of_it_is_built`,
`a_restored_parked_run_is_guarded_as_it_comes_back` and
`a_restored_parked_run_leaves_with_its_branched_run`
(`tests/branches/restored.rs`). Run starts:
`two_runs_side_by_side_restore_as_two`,
`two_runs_side_by_side_in_a_parked_run_restore_as_two`,
`a_stack_saved_without_run_starts_opens_as_one_run`,
`a_run_start_is_refused_by_kind`,
`a_run_start_in_a_branch_not_opened_is_dropped` and
`a_run_starts_with_the_first_entry_the_router_opens`
(`tests/branches/run_starts.rs`).

### A Router's guard decides an edit before it moves the stack

**Choice:** `Router::guard` takes one function, asked about each entry an edit
adds, bottom to top, before the stack or a navigator is touched (ADR-0443 §5).
`decide` runs it with nothing borrowed and marks the Router as deciding, so an
edit it makes is `RouterError::InGuard`. `push` and `replace` ask once, and
again at each redirect; `go_to` asks about the entries the stack does not
share, and about any it had counted on keeping that a popup's observer took
out. A redirect restarts the edit at its target, outside the run the edit was
made within, and `Redirects` ends a chain at a repeat or after five. The page
at `/`, below every location, is left out when it is not admitted under
another entry (`leaves_out_root`), so a protected root redirects to a sign-in
page that opens alone, unless the root is on the stack already: an entry that
stays is not asked about.

`admit_opening` runs it over what the Router opens with, in `create_state`. What
it does not admit of a link or a restored stack is cut, or replaced by the
floor once. When it does not admit the floor the stack is empty: the outer
navigator shows one page recorded as `Shown::Blank`, which stands for no entry,
so every read of the stack answers nothing, no pop moves it, and the first
admitted edit replaces it. `RouterHandle::location` and `current` answer an
`Option` for that state alone.

`RouterHandle::recheck` asks about the entries that are on the stack
(`recheck.rs`). Once the guard has answered it commits the cut before any other
user code runs: a popup's dismissal, the pages that leave, the go to where the
guard redirects the entry, or the floor. Each popup above the pages that leave
is dismissed by itself, so one that panics or pushes a page does not keep the
next. An entry the guard does not admit has thus left the stack whatever
panics or navigates after that, the outer navigator shows the blank page over
an empty stack at each sync, and the next edit or recheck takes a page such a
panic left off the screen. The state keeps the floor the
Router mounted with, which a refused bottom entry opens. It is not an edit of a
run, so a covered run's handle may ask.

**Pinned by:** `tests/router_guard.rs` and `tests/router_guard/recheck.rs`.

### Every Router page scopes a semantics route, and a labelled route names it

**Choice:** a Router page is an addressable screen, so the
Router wraps each one in `Semantics::scopes_route(true)
.explicit_child_nodes(true)`, and adds `names_route(true)` with the label when
`Routable::semantics_label` returns one. An assistive technology then hears a
route change on every navigation, with no app bar required.

**Unasserted:** no test pins this.

### A Router page's result is typed by its route, and its entry owns it

**Choice:** a route declares the type its page returns
(`Routable::result_type`, from `#[route("/x", returns = T)]`, `()` without
it), and a push or a pop of another type is refused before it moves anything:
`RouterHandle::push_for_result::<T>` reads the route's type before the guard
runs, and `pop_with` on a `RouterHandle` or a `PageHandle` reads what is on
top, a popup's own type included (ADR-0443 §6). `push_for_result` returns a
`RouteResult<T>`, a future of `Option<T>` over an `Rc`/`RefCell` channel:
neither `T`, the value nor the result is `Send` (ADR-0330 §3).

The Router holds each awaited result beside its stack, by `EntryKey`
(`src/navigator/awaited_result.rs`), not in the page: every page of a Router is an
`EntryPage` that takes no value, so the value it is popped with comes out of
the history's flush. With the history released, `PageStack::claim_result` takes
the result out of the entry the page shows before a scope runs, so a scope that
navigates cannot end it with no value. An
entry whose `Outlet` has not placed it yet, and one another `Outlet` takes
over, thus deliver their value, and a run handle's replacement of its bottom entry,
which keeps its shell page, ends the replaced entry's result. A value nobody
awaits, a plain `push` or a redirect to a page of another type, is dropped in
silence once the pop is told, so a `Drop` that navigates finds the stack
without the entry.

Every exit resolves the result: a value, or `None` for an entry that leaves
without one (a pop, a replace, a `go` that drops it, an unmount), and for a
push the guard redirected to a route of another type. A popup's result stays
in its route until it leaves, and then travels in the flush's outcome as a
page's does (`LeavingResult`). `NavigatorShared::apply` completes both last,
after the scopes, the observers and the disposals of that flush, so the waker of
a waiting task may navigate. What a flush owes is the history's, so a route hook
that panics delays a popup's value to the navigator's next flush. The result of
a Router's page ends with no value instead when an edit of the Router comes
before that flush: it finds the page gone and lets its entry go. An unmounted
navigator completes each still pending after the
history borrow is released, each contained so that a panicking waker or observer
leaves the rest to complete. Completion does not pop a route: a pop
through a handle that outlived the navigator still runs the route's `did_pop`,
so local history severs what it owes, and a value it carries comes back as
undelivered.

**Pinned by:** `push_for_result_resolves_to_the_value_the_page_is_popped_with`,
`push_for_result_of_another_type_is_refused_before_the_push`,
`pop_with_a_value_of_another_type_keeps_the_page`,
`a_page_left_without_a_value_resolves_to_none`,
`an_unmounted_router_resolves_its_pending_results_to_none` and the
`terminal-result-waker` row of `router_observer_failure_and_terminal_retirement`
(`crates/flui-widgets/tests/router.rs`), `an_unmounted_navigators_owed_removal_is_severed`
(`crates/flui-widgets/tests/navigator.rs`), `a_result_outlives_the_outlet_that_showed_its_page`,
`a_waker_of_a_pages_result_may_navigate`,
`a_value_nobody_awaits_drops_once_its_page_has_left`
(`crates/flui-widgets/tests/outlet.rs`),
`a_replaced_bottom_entry_takes_its_result_with_it`
(`crates/flui-widgets/tests/nested_router.rs`),
`a_scope_that_pops_again_does_not_lose_the_result`,
`a_shell_pops_with_a_value_of_the_entry_below_the_one_that_leaves`
(`crates/flui-widgets/tests/run_back.rs`), and `tests/ui/route_result_is_not_send.rs` on
`RouteResult`.

### Navigation commits precede observer effects

Router mutations commit the navigator history and typed route stack before
delivering observer callbacks. A reentrant pop therefore sees the admitted
route. `go` recomputes its shared prefix after popup dismissal, which can itself
reenter navigation. Outgoing and temporary route values retire outside stack
borrows; after a failure the remaining owners are still destroyed, each under
containment, and the first failure is the one raised (ADR-0281). This implements
ADR-0330's single navigation authority.
`router_and_widgets_app` covers reentrant push/replace/go, popup-prefix changes,
observer failure and next navigation; `router_observer_failure_and_terminal_retirement`
covers an observer failure followed by route-value and terminal retirement.

### Route locations preserve segment identity

`RoutePath` percent-encodes each segment with a context-specific ASCII set and
decodes exactly once after splitting, so an escaped slash stays inside one route
value. Malformed percent escapes and invalid decoded UTF-8 are rejected. Plus and
dot segments are literal path data, not form decoding or relative-URL operations.
A query is a list of pairs kept in order with repeats, each key and value encoded
with its own set; in the query `+` is a space, an empty value prints as the bare
key, and a pair with neither key nor value is no pair. Only the full location
carries the query, so `back_stack` opens the pages below a deep link without it.
`route_locations_preserve_encoded_segment_identity` pins canonical spellings and
rejection through the public routing API.

## Heroes

### Hero handles observe the presentation without owning it

A mounted Hero shares owner-local state through `Rc`, `Cell` and `RefCell`
(ADR-0175). Its render capability is a `WeakPipelineCell`: a retained flight or
handle cannot keep a closed presentation alive. Immutable `Hero` configuration
is prepared outside the slot borrow and committed as one `Rc` snapshot. Readers
snapshot it before authored child cloning; replacement retires it after the
borrow ends. Rebuild requests likewise snapshot their capability before scheduling.

Disposal withdraws configuration, rebuild capability, render access and the
placeholder before retiring captures. Registry removal and outgoing retirement
complete under one per-Hero first-failure context. A completed pop keeps its source
frozen while mounted; unmount removes that authority even from retained handles.

`a_retained_hero_handle_does_not_keep_its_presentation_alive` mounts a real Hero,
unmounts it, mounts a replacement with the same tag and closes the presentation.
It checks stale refusal, independent replacement identity and weak render-owner
release. `unmount_releases_hero_configuration_despite_a_retained_handle` verifies
capture destruction and reentry observe the withdrawn registration and inert
handle. These cases use the existing ADR-0083 test-access registry seam, which
is not exported to applications. The gesture completion case also measures the
destination's real child after the source disappears.

### A flight seat is shared; a flight is not

`navigator/flight_seat.rs` holds what any widget that hands its content to a
flying copy must leave behind: the render anchor it publishes, its measurement
(in an ancestor's or another seat's coordinates, asked again every time, never
cached) and the frozen placeholder with the `SeatHold` allowed to release it.
`Hero` sits on it, and so does Material's `OpenContainer`, through `__private`.
What a flight is (tag matching and divert for `Hero`, a route morph for
`OpenContainer`) stays with the flight.

### Hero registration follows mounted identity

A Hero's match tag belongs to its current immutable configuration; its mounted
identity is the shared handle. Tag updates move registration without recreating
the state. The registration record retains its current tag, registry and passive
release authority. Rejected duplicates have no release authority, and an old
authority cannot remove a replacement. Scope dependencies notify on registry replacement and refresh after
GlobalKey reparenting. Old registration is withdrawn before new admission and
outgoing captures retire outside storage borrows under first-failure recovery.

`changing_a_mounted_hero_tag_moves_its_registration` measures the updated child
through the same handle. `retagging_to_a_duplicate_preserves_the_existing_winner`
checks first-wins matching and harmless rejected cleanup.
`replacing_a_hero_scope_moves_the_existing_hero` and
`reparenting_a_hero_moves_registration_without_recreating_it` verify scope adoption
and preserved mounted state through the existing test-access registry seam.
`reparenting_an_unscoped_hero_adopts_its_first_route` also starts with no scope:
the inherited lookup miss remains an ancestry dependency until reactivation.

### Hero matching runs outside storage borrows

Route registries and flight registries share private owner-local tag storage.
Authored hashing precedes borrowing; equality runs against owning bucket pins.
The result revalidates the complete ordered bucket by allocation identity before
admission or lookup. One fresh comparison is permitted after mutation; a second
invalidation refuses the requested operation while independently accepted changes
remain authoritative. This follows the bounded comparison policy of ADR-0126.
Removal uses cached hash and a typed weak allocation identity, without key callbacks.
Admission rollback exists before outgoing comparison pins retire. Removed flights
enter the deferred retirement queue before scheduling or key retirement calls out.

`registry_key_callbacks_can_read_their_registry` mounts real Heroes and drives
PageRoute flights with authored hashing and equality reading the same route or
flight registry through the existing test-access seam. It observes a real shuttle
and subsequent landing. `hero_registry_matching_preserves_authority_under_reentry`
uses the private registration seam for same-length replacement, repeated mutation,
hash/equality failure, passive release, formatting reentry and snapshot retirement.
Its physical last-release cases cover aliases, healthy destruction, an incoming
unwind and a first key failure, destroying every key once (ADR-0281).

Nested visibility snapshots sources before resolving them. Traversal retains
owning registry identities and visits each once, preserving local-first matching
without recurring through a cycle. The private resolver case
`nested_hero_resolution_preserves_local_identity_through_cycles` pins this graph
contract; ordinary application trees do not expose the resolver constructor.

### Hero controller attachment and recording ownership

The controller's attachment and diagnostic counter are owner-local cells. One
`Rc` recording owner shares measurements and manifests with queued post-frame
callbacks. `HeroTag` cloning retains its `Arc` identity and invokes no authored
key code. Physical recording retirement withdraws both collections before
destroying manifests; the existing terminal policy preserves an opaque tail
after the first failure.

Attachment commits its replacement before releasing outgoing navigator handles.
`replacing_a_hero_navigator_retires_routes_after_attachment` seeds an ordinary
`SimpleRoute` whose capture destructor reads the same controller, installs a
third attachment or fails. It verifies the committed replacement, independent
handle lifetime and the next healthy detach/attach. The private
`hero_controller_terminal_retirement` matrix additionally covers recording
aliases, healthy destruction, a first failure and an incoming unwind, with
every manifest and capture destroyed once (ADR-0281).

### Hero placeholders belong to logical flights

A placeholder carries the allocation identity of its logical flight alongside
its geometry and child-preservation role. Mounted Hero identity alone cannot
authorize cleanup: the same mounted Hero can already belong to a replacement
flight when an old subscription's cancellation returns. Flight completion and
abort compare the captured flight identity before changing the placeholder.
Diversion retains the identity; a new flight allocates a fresh one. A completed
source keeps a settled placeholder. Unmount clears either state. Gesture
filtering separately restores an excluded Hero's placeholder, including before
the previous flight's deferred completion drain. The mounted
`an_excluding_gesture_restores_pending_programmatic_placeholders` checks this
ordering and verifies the subsequent drain cannot refreeze the restored Hero.

`hero_flight_terminal_retirement` launches actual replacement flights through
the private subscription-cancellation seam, both during cleanup and before it.
It verifies abort, both terminal statuses, first and later failures, and a
fresh flight after recovery. Moving cleanup before callouts alone cannot protect
the replacement already admitted before cleanup; allocation identity also avoids
a wrapping generation counter. Placeholder borrows contain only framework-owned
geometry and identity markers and end before rebuild scheduling.

### Hero rect mappings execute outside flight guards

The shuttle publishes only finite coordinates and representable non-negative
sizes. Invalid mapping output preserves the last accepted rect; finite inverted
axes collapse at their original origin, including a negative difference that
underflows. Manifest admission applies the same domain before seeding the cache.
Each read reserves publication authority before sampling. A nested read,
redirection or re-aim invalidates older authority, and cancellation makes retained
flight readers inert. Mapping and factory retirement finish before publication
because their destructors can reenter too. The final frame samples before logical
completion so retained readers preserve the accepted landing geometry.

A missing destination fades over the remaining uneased route progress, reversed
for a pop. Spatial easing and rect remapping cannot become fade interval bounds:
overshoot remains valid for geometry, while opacity has its own bounded domain.
Diversion replaces the fade clock with the new manifest's route and resets its
anchor. `disappearing_hero_destination_keeps_a_finite_fade` unmounts a destination
through its lifecycle rebuild handle, checks gradual fading after curve recovery
and final zero opacity, and covers push, pop and both direction-changing diversions
with linear, overshoot, undershoot, NaN and both infinite curve samples.
Its visible-redirection row restores the destination, diverts the same faded
shuttle to a new page and checks full opacity followed by normal landing.

`hero_geometry_samples_preserve_the_last_finite_shuttle` drives mounted PageRoute
flights through NaN, infinity, positive extent overflow, inverted axes and recovery
on the same flight, then checks its retained landing rect.
`hero_geometry_reentry_preserves_the_newer_authority` exercises factory,
evaluation and mapping destruction: a nested accepted read wins; public observer
detachment rejects the outgoing sample and a subsequent flight lands normally.
Both use the existing ADR-0083 flight probe shared with the actual shuttle producer.
The private `measured_hero_rectangles_must_fit_the_shuttle_domain` pins defensive
manifest admission; ordinary measured boxes do not produce the overflowing fixture.
`hero_geometry_capacity_refuses_without_reissuing_authority` seeds the private
terminal counter, verifies one final accepted read and permanent refusal, including
a nested refusal that revokes the last pending publication.

Hero snapshots its owner-local rect factory before invoking user code. The
factory, its returned mapping and that mapping's destructor can read the same
flight without holding a flight storage borrow. `Animatable<Value = Rect>` allows
custom mappings to retain owner-local state without worker-thread bounds.
`hero_rect_mappings_are_owner_local_and_reentrant` drives a mounted navigator
flight through all three reentry points, verifies the committed shuttle rect,
and checks that the flight subsequently lands.

The flight's rect, opacity, fade anchor and lifecycle flags use owner-local
`Cell` storage. Terminal status is `Cell<Option<AnimationStatus>>`, shared with
the relays that report it. Coherent manifest facts and owning slots use short
`RefCell` borrows. The shuttle configuration has an `Rc` snapshot; cloning a
`BoxedView` shares it, so no authored `Clone` runs under the slot borrow, and
retiring that configuration happens after the borrow ends.

Diversion rechecks cancellation after rect mapping returns, before freezing its
selected heroes. `cancelling_a_hero_mapping_does_not_refreeze_the_previous_page`
cancels through factory, transform and mapping destruction, then returns to the
previous page and verifies actual taps reach its restored child.

Teardown withdraws its cancellation rights and snapshots both heroes before
calling out. Subscription cancellation, overlay removal and each placeholder
restoration share one first-failure context with registry retirement. Controller
detachment completes the remaining flights before resuming a cancellation
failure. `hero_flight_terminal_retirement` uses the private cancellation seam
to pin first and later contained failures, peer restoration and fresh admission.
Physical last
release withdraws owned fields before the same cleanup protocol; an incoming unwind
destroys them under the same containment (ADR-0281). ADR-0178 governs
the cancellation bridge to the animation and foundation layers.

Reversing a flight between the same heroes retains its rect factory and evaluates
the original endpoint order at mirrored progress. Swapping endpoints alone
does not reverse an arbitrary mapping. A different destination selects a new
forward mapping. `a_nonlinear_hero_pop_retraces_the_airborne_push` checks several
points on an asymmetric path, a conflicting return-side factory, redirection to
a third hero and subsequent landing through a mounted navigator.

The factory snapshot and its returned mapping use the navigator's terminal
ownership policy. Healthy reads retire both normally; after evaluation fails,
the mapping is destroyed by the unwind and the evaluation failure is the one
raised (ADR-0281). `hero_rect_mapping_failures_preserve_recovery` covers
factory, evaluation and destruction failures, healthy destruction, and a fresh
read and landing through the same flight.

### Replacing a `HeroController` retires its in-flight flights, restoring both heroes

**Rule:** FLUI names the rule, justifies it, and pins it with a test. This entry
is local to the crate, so it lives here rather than in an ADR.

**Choice:** when a `HeroController` is detached — replaced by
`NavigatorHandle::add_observer` (which takes the auto-installed default),
removed by `remove_observer`, or its navigator unmounts —
`HeroController::did_detach` calls `FlightManager::finish_all`, which **aborts**
every flight still in the air: it removes each overlay entry and calls
`end_flight(false)` on **both** heroes. Distinguishing an abort from the
ordinary `finish` is load-bearing: a normal `finish` ends one hero hidden and
the other revealed, chosen by the terminal animation status, whereas an abort has no status to choose with
and must leave both pages — which stay alive and in the stack — showing their
real children rather than a blank placeholder.

**Why abort rather than leave the flight.** The controller is a swappable
observer, so a detach does not tear down the tree and frozen placeholders would
stay visible. The flight it
launched is retired through a `Weak<FlightManager>` held by the overlay entry's
shuttle (`FlightManager::finish`'s `manager.upgrade()`). A detached controller
drops its `FlightManager`, so that upgrade returns `None` from then on: the
flight can never be retired, its overlay entry leaks, and the shuttle paints at
its end rect forever. Finishing/cancelling (not transferring to the replacement)
is the rule because a flight is owned by the controller that launched it — its
`from`/`to` route animation values and its gesture wiring all belong to that
controller's measurement pass, and re-parenting them onto a replacement would
mean guessing a flight plan the replacement never measured.

**Consequences, named rather than left to be discovered:**

- **The auto observer's flight is gone the moment a manual controller is
  installed.** `NavigatorHandle::add_observer` calls `did_detach` on the
  auto-installed default before attaching the new observer, so installing a
  `HeroController` mid-flight retires the auto observer's flight immediately —
  the overlay count returns to its pre-flight value in the same call. The
  fixture `gesture_fixture_with`'s doc documents this rather than the previous
  "survives `install`" leak.
- **`finish`'s retired-then-drain discipline is preserved.** An abort goes
  through the same `retire` (drop the flight from the registry, park it in
  `retired`, schedule the coalesced end-of-frame drain) as a normal `finish`,
  because `did_detach` runs owner-local (from `add_observer`/`remove_observer`/
  dispose) and never inside an animation status listener — but the park still
  costs nothing and keeps the drop outside the animation listener family, the
  one invariant the type docs rest on.

Detachment withdraws the navigator and replaces the manager's admission identity
before cancellation calls out. A queued measurement holds its original identity
and cannot launch after replacement. A pending flight is registered before its
placeholder wakes or shuttle builder runs; cancellation can therefore restore it
before it publishes an overlay entry. A divert commits its new hero pair before
freezing that pair or invoking its builder, so cancellation restores the selected
destination. Retirement compares the flight identity as well as its tag, so a
stale terminal delivery cannot remove a replacement using the same tag.

Matched launches share failure custody. A failed builder restores its selected
heroes, and the remaining matched launches are attempted before the first failure
propagates. Detachment refuses that remaining tail. This does not promise recovery
from arbitrary failures inside user-owned aggregate destructors.

**Tests:** `replacing_the_hero_observer_inside_its_builder_cancels_the_flight`
checks initial creation and diversion through a mounted Navigator, verifies the
destination accepts taps after cancellation and then launches a fresh flight.
`replacing_the_hero_observer_cancels_queued_measurement` pins queued cancellation.
`a_failed_hero_builder_restores_its_child_and_allows_a_fresh_flight` checks builder
failure on initial creation and diversion, real hit testing and fresh admission.
`hero_builder_cancellation_and_failure_account_for_the_matched_tail` checks
cancellation, a healthy tail and competing builder failures.
`hero_flight_terminal_retirement` pins stale retirement through the private
terminal-delivery seam, along with opaque ownership cleanup.

## App and localization

### Inherited presentation data

Focus traversal's lazy rectangle provider reads only published complete layout.
An incomplete paragraph or competing checkout leaves the node's explicit fallback
rectangle available; replacement completion restores its live render geometry.
The runtime's `parked_text_preparation_does_not_publish_partial_ime_geometry`
also pins the focus and lifecycle hit-test paths through an actual editable.

`MediaQuery` and `MediaQueryData` live in `flui_view::environment`; this crate
and its tests import the types from there, and package authors reach them as
the SDK's `flui_sdk::view::environment`. `flui_widgets` owns no presentation-data
module: the `app` module provides the shell and `SafeArea`, not the source of
inherited presentation data. The gesture arena and the shared frame registry
(`GestureArenaScope`, `VsyncScope`) live there too, for the same reason: they
are views the presentation installs, not catalog widgets. Field-specific
dependency behavior is pinned by `a_size_only_change_rebuilds_size_and_whole_readers_only`.

`MediaQuery::motion_of` observes the presentation's resolved policy, while
controllers obey the clock rather than an inherited subtree override. Physical
scroll and viewer inertia explicitly use Preserve; ordinary transitions remain
Normal (ADR-0195). Loading indicators use Normal and visible static feedback under
Reduce (ADR-0192). `TickerMode::is_enabled` exposes effective configured permission
for representation; registry topology still owns delivery. The private inherited
wrapper remains present across permission and binding changes, retaining descendants.
`keyed_indicator_moves_between_configured_permissions_without_restarting` pins
that continuity. Runtime publication is pinned by
`system_motion_change_reaches_media_query_and_the_clock`.

`WidgetsApp` resolves its locale from the ordered `preferred_locales` against
`application_locales`, the languages the build declares, and subscribes only to
the field it reads: neither the preferred ones under an explicit locale, nor the
declared ones beside a list of its own
(`an_application_is_rebuilt_for_the_languages_it_reads`).
Complete locale identity determines exact matches before the established
script/region/language fallback (ADR-0173). A nested `MediaQuery` remains a whole
replacement; it does not fall through to an ancestor for an unavailable field.
`locale_override_removal_uses_the_nearest_current_preferences` pins override
removal and nested-provider precedence. The runtime's
`preferred_locales_select_resources_and_direction` exercises loaded resources.

`Text` is one element that owns its paragraph. It reads inherited text sizing and weight
adjustment while it configures the paragraph, as Flutter's `Text` reads
`MediaQuery.textScalerOf` and `boldTextOf` in its build
(`flutter/flutter@3.50.1`, `packages/flutter/lib/src/widgets/text.dart:757` and
`:729`). It and `RichText`, the paragraph without what is around it, read the ambient
`Directionality` through `RenderObjectContext::depend_on` where they name no direction of
their own, as Flutter's `RichText` reads it in `createRenderObject` and
`updateRenderObject` (`basic.dart:6665` and
`:6687`): a direction change reconfigures the same render object
(`a_text_run_reads_the_ambient_direction_unless_it_names_one`), and a run that names a
direction takes no dependency on it (`a_named_direction_takes_no_dependency_on_the_ambient_one`). They
take the language of the nearest `Localizations` from the same `Directionality`, or from
`Localizations` where another `Directionality` stands between (ADR-0574 §2,
`texts_are_drawn_in_the_language_of_the_locale`), and `CustomPaint` takes it there for its painters. A `RichText` built
directly reads no `MediaQuery` and lays its spans out at their authored sizes unless it
is given a sizing, as Flutter's defaults to `TextScaler.noScaling` (`basic.dart:6535`),
so the ambient direction and language are its only dependencies; `Text` lays out at the `MediaQuery`'s
sizing, or at the presentation's with no `MediaQuery` above
(`media_text_scaling_changes_the_laid_out_text`,
`the_system_text_scale_grows_each_span_once`). Native settings never enter
`RenderObjectContext`. The paragraph update reports layout and semantics invalidation
when sizing changes, so the same render object produces updated geometry. Weight
changes likewise invalidate layout and semantics; EditableText forwards the same inherited adjustment to its painter.
The common shaping policy runs after authored span inheritance (ADR-0174).
`Text` merges its style over the ambient one first. `MediaQueryData`
carries one validated numeric sizing policy rather than a writable scalar.
The nearest provider replaces the outer policy, including fixed sizing;
copying parent data preserves its policy while changing another field.
Without a provider, the render pipeline supplies the policy. Removing a provider
restores the current outer authority. Raw system text-scale observations retain
their separate admitted range `1/64..=64`. Initial sizing is pinned by
`media_text_scaling_changes_the_laid_out_text`; live updates, restoration from
authored size and nested override retention by
`a_text_scale_change_relayouts_a_preserved_text_subtree`. Each span resolves
once, from its own authored size: unstyled text from the default, ambient
styles after `Text` merges them, and fixed spans not at all. The paragraph's
intrinsics measure the same resolved sizes as its layout.
`the_system_text_scale_grows_each_span_once` pins this under the runtime's root
policy, with no provider of the test's own.

A `Text` or a `RichText` holds a span tree and the widgets of its measured placeholders as one
`InlineContent`, which only an `InlineContentBuilder` fills, so no caller pairs the two (ADR-0452 §8).
The widgets are the children of the paragraph's own element: `Text` answers them from
`RenderViewState::children`. Each reads the ambient sizing itself, so its text is scaled once
(`text_inside_an_inline_widget_is_scaled_once`). A widget has no equality, so two texts are equal only
where they hold the same list of widgets, and one whose widgets were built anew is rebuilt
(`a_text_with_inline_children_is_rebuilt_when_its_children_are_built_anew`).

Under a `SelectionArea` a `Text` puts a scope around each of its widgets that names the text and the
widget's ordinal, and a `Text` inside registers with it. `ReadingOrder` (`text/selection_area/order.rs`)
is the one owner of where two positions fall: a nested text stands in its placeholder's character, and
what is covered, highlighted, copied, and stepped to by a key is read from that order (ADR-0452 §6;
`tests/selection_area_nested.rs`). A text that a `GlobalKey` moves into an area or out of one gains or
loses those scopes, so the widgets among its words are built anew.

`Icon` resolves its square and glyph from one logical size. Its default stays
fixed; `IconThemeData::apply_text_scaling` opts both into the nearest inherited
policy, including an explicit icon-size override. `RenderIcon` resolves during
measurement and shapes the glyph at that admitted size with fixed sizing,
without applying inheritance again. Ordinary text retains
its inherited sizing and weight preferences. The public producer row
`icon_text_sizing_keeps_box_and_glyph_together` checks raster glyph keys and the
allocated square across live changes, exact answers, fractional sizes and theme
policy; tight constraints can allocate a rectangle without changing glyph size.
The widget's canonical Semantics wrapper publishes an explicitly authored label
with no role of its own, including a labelled absent glyph, so inside a button
or another control the label names the control's node, as Flutter's `Icon` does;
alone it is a text node. Decorative icons publish no font
codepoint label. `icon_labels_reach_the_assembled_accessibility_tree` checks the
assembled tree across label replacement and removal.

`EditableText` subscribes during its own build and carries sizing through its
appearance value to `RenderEditable`. The editor retains authored styles and
document offsets; selection and caret position use the newly laid-out paragraph.
The default caret follows the laid-out line height, including empty text and
authored font sizes, through `RenderEditable`'s automatic-height policy.
`RawTextField` preserves that default. An explicitly configured caret height
remains a logical length; removing the override restores automatic height. Mount/update
equivalence and restoration of glyph/caret geometry are pinned by
`inherited_text_sizing_updates_editable_glyphs_and_caret`. The field's
intrinsics and a tap both resolve against the glyphs of the current scale,
after a live change in either direction:
`a_field_measures_and_hit_tests_the_current_text_scale`.

### Global widgets localizations live in the catalog, not in a separate package

**Choice:** `GlobalWidgetsLocalizations` and `GlobalWidgetsLocalizationsDelegate`
live in `flui-widgets`' `localization` module, next to the
`WidgetsLocalizations` contract they implement. Which way a locale runs is
`Locale::is_rtl` in `flui-platform`, the one answer every layer reads.

**Why not a separate package.** A separate package pays off when it carries
translated strings. Here there are none: every string
forwards to `DefaultWidgetsLocalizations`, and the only behavior is the
direction and the delegate. A separate crate held these in a layer of its
own, which ADR-0081 deleted.

**Consequences:**

- The delegate's `is_supported` is always `true`: a gate on "this locale has
  translated strings" would, with no translations for any locale, only
  produce false negatives.
- Translated string catalogs, when they arrive, are a separate decision
  about where FLUI sources translations; they do not reopen a crate here.

**Tests:**
`flui-widgets::tests::localizations::the_global_delegate_makes_an_rtl_locale_subtree_rtl`
mounts `Localizations` with the global delegate for `ar` and reads
`Directionality::of` from inside the subtree; the unit tests in
`localization/global_widgets_localizations.rs` pin the table, the `iw`
alias, and `is_supported`.

### `WidgetsApp`: one page or a bare Router as the routing subtree

**Choice:** `WidgetsApp::router(Router<R>)` keeps the Router as a
`BoxedView` and mounts it bare, under the same `builder`, `DefaultTextStyle`
and `Localizations` bands; each of its pages has its route's focus scope. The
app has no navigator of its own: the Router's is its root navigator, and its
facade refuses a stray page pushed through `NavigatorHandle::maybe_of_root`.
`WidgetsApp::new(home)` makes a navigator holding the one home page, a
`PageRoute` with its `PageScope`, on which popups open. No shell takes a
navigator handle or observers (ADR-0330 §4), so there is no configuration
that one form would ignore and no form type parameter. The shell is one view
type: a rebuilt app updates the boxed Router in place, so the stack and page
state survive, and an update between the home and router forms lets go of
the home page's navigator or makes a fresh one. Its Router owns the
presentation's URL as any outermost Router does ("The `Router` is derived from
the route type"). **Tests:**
`tests/widgets_app_router.rs`
(`switching_widgets_app_from_home_to_router_releases_the_navigator`,
`widgets_app_router_navigates_by_handle_and_the_url_follows`) and
`tests/widgets_app.rs` (`home_is_seeded_once_as_the_root_route`). The
Router's navigator as the app's root navigator, refusing a stray page; no
focus scope above the Router; and a rebuilt app keeping its stack:
**Unasserted:** no test pins this.

