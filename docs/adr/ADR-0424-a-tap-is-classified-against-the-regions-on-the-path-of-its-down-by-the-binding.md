# ADR-0424: A tap is classified against the regions on the path of its down, by the binding

- **Status:** Proposed (2026-12-08)
- **Date:** 2026-12-08
- **Related:** [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) (§2 rule 4,
  who admits a hold, is the section the change that accepts this record supersedes, and §1's
  ownership table is the table it extends by one row; the other rows and rule 5 stand);
  [ADR-0207](ADR-0207-host-input-boundary-and-timeline.md) (a contact, its sequence, an
  embedded surface);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) and
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (state is
  committed before a callback runs, and the first panic is kept);
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (owner-thread state); [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (ids);
  [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (the rung each rule takes);
  [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (popup routes);
  [ADR-0342](ADR-0342-a-value-added-to-a-closed-union-breaks-the-agent-protocol.md) and
  [ADR-0080](ADR-0080-agent-protocol-desktop-contract.md) (the agent's unions and error codes);
  [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (the doors a test uses)
- **Sources:** `flutter/flutter@f452c9e27c91f76dd73ca2dceeee52d647147d54`,
  `packages/flutter/lib/src/widgets/tap_region.dart`, `widgets/raw_menu_anchor.dart`,
  `material/menu_anchor.dart` and `material/popup_menu.dart`; `androidx/androidx`, branch
  `androidx-main`,
  `compose/ui/ui/src/androidMain/kotlin/androidx/compose/ui/window/AndroidPopup.android.kt` (read
  2026-12-08, no commit pinned); the HTML Standard, "Popover light dismiss"
  (<https://html.spec.whatwg.org/multipage/popover.html#popover-light-dismiss>, read 2026-12-08);
  the issue threads under "More information". Each is cited inline. FLUI paths are at commit
  `6a8a479d`.

## Context and problem statement

A text field that drops focus on a tap elsewhere, a menu that closes on a tap outside it, and a
dropdown whose menu counts as part of its button all ask one question: was this tap inside me
or outside me. FLUI answers it in one place today: a route pushed with
`PageHandle::push_popup` puts an absorbing barrier under its page, and a tap on a dismissible
barrier pops the route (`crates/flui-widgets/src/navigator/modal_route.rs:398`). The barrier
takes every pointer under the popup, so a scroll, a hover and a secondary click outside an
open menu do nothing, and a surface that is not a route (a field, an overlay entry) has no
answer at all. A widget that wants one writes a full-window `Listener` and compares
rectangles, which is wrong under an overlay, a clip or a transform.

Flutter answers with `RenderTapRegionSurface`, a render object around the application that
caches the hit-test result of each pointer and compares it with a registry of
`RenderTapRegion`s (`tap_region.dart:204`, `:312`, `:354`). That shape does not fit FLUI: the
hit path is owned by the driver, a `PointerTarget` is data, and a render object's handler does
not see the path (`crates/flui-rendering/ARCHITECTURE.md`, "The hit-test path is driver-owned").
What a render object can do is mark its entry: `RenderObject::metadata()` returns a
`HitMetadata`, a hit entry carries its render id (`HitTestEntry::target`), and the gesture
binding already reads one kind of metadata on the path (`FirstClickTarget`, read by
`first_click_route`, `crates/flui-interaction/src/binding/mod.rs:184`).

What the code fixes before any decision:

| Fact | Evidence |
|---|---|
| A hold is an admission kind. On its admission the members without a motion role lose, and such members joining later are refused | `ArenaEntry::add`, `reject_discrete`, `is_held_on_down` (`crates/flui-interaction/src/gesture/arena/entry.rs:414`, `:486`, `:477`) |
| A hold left alone wins by default when the deferred resolutions drain after the down's close, not at the up. A default win hands nothing off: only `Resolution::Claimed` calls `feeder.hand_off()`, which is what cancels the other `Listener`s of a route | `follow_up` (`entry.rs:307`), `drain_deferred_resolutions` (`arena/mod.rs:2871`), `resolve_weak` (`entry.rs:591`) |
| A member that joins through `ArenaMembership::join` has no feeder, so even a claimed win of it would cancel no `Listener` | `crates/flui-interaction/src/gesture/recognizers/contact.rs:86` |
| `HoldGestureRecognizer` never asks for the contact: its `accept_gesture` is empty and it resolves nothing | `crates/flui-interaction/src/gesture/recognizers/hold.rs:261` |
| The arena's public surface names no role. `GestureArena::is_held` is the sweep hold of a contest, another thing; `GestureObservation::Joined` carries a member and its composition; `is_held_on_down` is private to `entry.rs` | `arena/mod.rs:2762`, `crates/flui-interaction/src/gesture/observer.rs:280` |
| Two producers admit a hold on `main`, not one: a scrollable touched while it moves, and a double tap that joins a bounced second down so that no tap wins it | `hold.rs`, `crates/flui-interaction/src/gesture/recognizers/double_tap.rs:110`, test `double_tap_bounce_yields_no_tap_of_its_own` |
| `PointerSequences` removes a cached route in three functions: `detach` (one contact, one caller), `drain` (all, two callers) and `admit`, which drops whatever route its pointer already had. `CachedPointerRoute` derives `Clone` and shares its per-contact state by `Rc` (`capture`) | `crates/flui-interaction/src/binding/pointer_sequences.rs:42`, `:425`, `:431`, `:441`; `binding/mod.rs:2333`, `:1262`, `:2757`, `:1779` |
| A detached route with a contact reaches `finish_terminal_sequence` with its terminal event, from the terminal arm, `supersede` and `drain_capture_losses`. `abandon_detached_sequence` runs only where no route was cached. The two callers of `drain` deliver no event to a route; on a lifecycle pause the arena still tells its members (`abandon_all`), and a close that preserves a failure tells none | `binding/mod.rs:1888`, `:2375`, `:2573`, `:2587`, `:2617`, `:1252`, `:2753` |
| A callback of one event can dispatch another: the binding guards a contact being retired (`try_retire`) and expects contacts admitted from inside a cancellation | `binding/mod.rs:1737`, `:2570` |
| A first click is hit-tested, then its path is cut to the first-click box and its subtree before the route is resolved; one with no such box is refused before it takes a sequence or reaches a target | `binding/mod.rs:1696` to `:1712` |
| The closure a down is hit-tested with returns a `HitTestResult` and nothing else. When the tree cannot answer (its layout is withdrawn, or a frame phase holds it) the runtime logs and returns the empty result, which the binding cannot tell from a miss | `binding/mod.rs:881`; `crates/flui-runtime/src/ui_runtime/input.rs:902`; `ViewHitTest::TreeBusy`, `crates/flui-runtime/src/renderer_binding.rs:70` |
| A down on an embedded surface is hit-tested from the surface's root, a subtree of the same render tree, so its path holds nothing above that root | `crates/flui-runtime/src/presentation/embedded_surfaces.rs:103`; `PipelineOwner::hit_test_from`, `crates/flui-rendering/src/pipeline/owner/hit_test.rs:82` |
| The hit test's own gate for "the window shows this box" reads the last layout's placements, the last paint's child order and the last composite's hidden followers. It does not read `needs_layout`, and it is private. `PipelineOwner::presented_placement` answers `None` for a node awaiting layout | `is_shown_box`, `hit_test.rs:100`; `paint_walk_draws`, `crates/flui-rendering/src/pipeline/owner/placement.rs:97` |
| Every modal route builds one overlay entry, a `Stack` of its barrier and its page. A route that is not opaque hides the entries beneath it from assistive technology, and its dismissible barrier publishes a dismiss node under the mobile and macOS conventions | `modal_route.rs:1007`, `:48`, `:1584` |
| The one menu FLUI has, `ContextMenuArea`, is a `PopupRoute` with a dismissible barrier, and its state closes the menu when it is disposed | `crates/flui-widgets/src/popup_menu.rs:140`, `:583` |
| A semantics node records the render object that formed it. Configurations merged into it keep no identity of their own. A region node (a link in a paragraph) records its host render object instead, readable only inside `flui-semantics`. An unbound node has neither | `crates/flui-rendering/src/pipeline/owner/semantics.rs:942`; `SemanticsNode::source_render_id`, `hosted_region` (`crates/flui-semantics/src/node.rs:209`, `:219`) |
| An accessibility action is resolved and invoked by `PresentationState::dispatch_semantics_action`, which checks for a closing presentation once, at entry, and answers `Ok(())` whatever the handler did. The agent sets its panic answer to "the handler panicked" before the dispatch and maps an error it does not name to `NodeNotFound`. A host counts `Ok` as handled and anything else as dropped | `crates/flui-runtime/src/presentation/accessibility.rs:184`; `crates/flui-runtime/src/ui_runtime/agent.rs:1132`, `:1143`; `crates/flui-runtime/src/ui_runtime/input.rs:989` |
| `EffectKind` is a closed union of four values; `ErrorCode` is an open one whose reader reads an unknown code as `platform` | `crates/flui-protocol/src/act.rs:61`, `crates/flui-protocol/src/error.rs:66`, `OPEN_UNIONS` in `crates/flui-protocol/tests/wire_schema.rs:295` |
| `flui_testing::a11y::invoke_semantics_action` resolves and invokes by hand from a `PipelineCell`. Its three callers are `Harness`, `LaidOut` and `gesture_alternatives.rs` of `flui-testing`, each of which holds a presentation | `crates/flui-testing/src/a11y.rs:663`, `crates/flui-testing/src/widgets/harness.rs:218` |
| The presentation builds its `GestureBinding` first and its `BuildOwner` after, in two constructors, and passes the focus manager to the owner through `with_focus_manager` | `crates/flui-runtime/src/presentation/assembly.rs:44`, `:157`, `:462` |
| `SemanticsAction` is `#[non_exhaustive]` with 21 variants and an `ALL` list, both emitted by the `vocabulary!` macro | `crates/flui-protocol/src/semantics.rs:367`, `crates/flui-protocol/src/vocabulary.rs` |

Scope: `flui-interaction` (the event, the registry, the contact's record in the binding, the
answer of a down's hit test), `flui-objects` (`RenderTapRegion`, `RenderTapRegionScope`),
`flui-view` (the capability and the activation door), `flui-runtime` (wiring, the hit closure,
the outcome), `flui-semantics` (the render object of a resolved action), `flui-protocol` (the
class of an action and one error code), `flui-sdk`, `flui-testing` and `flui-widgets`
(`TapRegion`, `TapRegionScope`, the popup route's two forms, the field's overlays). In
`flui-rendering`, a crate of the frozen pipeline, two predicates over the records of the last
frame become public (§3): one exists and is private, one is new. The pipeline gains no
behaviour.

The question: who decides that a tap is inside or outside a region, from what, for which
origins and in which phases; what a region that consumes an outside tap does to the contact
and to an accessibility activation; and which of the barrier and the region closes a popup.

## Decision drivers

- The hit path is driver-owned. A decision that needs the path inside a pointer handler
  changes `flui-rendering`.
- Geometry does not decide. An overlay above a region, a clip around it and a transform over
  it all make a rectangle test wrong.
- An open menu does not freeze what is under it. A scroll, a drag, a hover and a secondary
  click outside it run, and only a tap outside closes it. Flutter's `RawMenuAnchor` and
  `MenuAnchor` work so, with `consumeOutsideTaps` off by default
  (`raw_menu_anchor.dart:235`, `:854`; `menu_anchor.dart:261`), and so does the HTML Standard's
  light dismiss, which lets every event through. A menu bar needs it: the pointer moves from
  one open menu to its neighbour. Whether a scroll then closes the menu is the menu's rule
  (`RawMenuAnchor` closes when an ancestor scrolls, `raw_menu_anchor.dart:568`), not the
  region's. A modal surface, a dialog or a sheet, is the opposite case and stays behind a
  barrier.
- One surface has one way to be dismissed by a pointer. Two that both answer an outside tap
  have an order between them that nobody decided.
- One contact has one owner (ADR-0208 §2 rule 7), and a raw `Listener` keeps a contact that
  nobody claimed (rule 5). `EditableText` runs its selection drag in a raw `Listener`.
- An answer is read from the frame on screen. A read that changes between two frames (a node
  marked for layout, a history written at a push) makes the result depend on how a host
  batches input against frames.
- State that only the owner thread touches is `Rc` and `RefCell`; a callback runs with the
  borrow released and the state committed (ADR-0287, ADR-0323).
- A rule has one owner at the seam. A widget that has to remember to tell the registry
  something is a rule held by one caller.
- A pointer and a screen reader that reach the same control get one behaviour from the
  regions around it.
- A contact costs the registry work at its down and at its end. Nothing is read per frame, a
  move costs one comparison, and a presentation with no region pays one empty check per down.
- The agent protocol's closed unions stay closed (ADR-0342).
- The defects other trackers record for this behaviour are the checklist ("More information").

## Considered options

Who classifies a contact:

1. The binding owns a registry and records, at the down, which live regions the full hit path
   is inside. A consuming region joins the contact as a hold. Liveness is read from the tree
   the hit test read. A popup route is in one of two forms, a modal barrier or a region. One
   door classifies an accessibility activation by render ancestry.
2. A surface render object around the application that caches hit results, as Flutter has.
3. A global pointer listener that tests each region's rectangle.
4. Classify at the down and again at the up, and act only where the two agree, as the HTML
   Standard's popover light dismiss does.

Within option 1:

5. Consume an outside tap by claiming the contact, as Flutter does.
6. Take liveness from the navigator: an observer, the route's currency read at build, or the
   currency of every enclosing page read at the down.
7. Report a tap from the arena's winner instead of from the contact's travel.
8. Keep the absorbing, dismissible barrier as the one outside-press form of every popup
   route, and let regions serve only surfaces that are not routes.
9. Give every popup route a region and no barrier.
10. Classify an activation by hit-testing the centre of its node, as Flutter does.
11. Classify no activation: hide what lies outside a consuming region from assistive
    technology while it is open.
12. Report a stopped activation to the agent as a new `EffectKind`.

## Decision

Chosen option: 1, because it is the only one that reads the path where the path already is,
keeps the answer of a contact fixed from its down, and leaves a drag, a scroll and every raw
`Listener` under an open menu as they are without an open menu.

### §1. The event

```rust
// flui-interaction
#[non_exhaustive]
pub struct TapRegionEvent {
    pub phase: TapPhase,
    pub buttons: PointerButtons,
    pub origin: TapOrigin,
}

#[non_exhaustive]
pub enum TapPhase { Down, Up, Cancel, Tap }

#[non_exhaustive]
pub enum TapOrigin { Pointer(PointerKind), Semantics }
```

- A region that hears a contact's `Down` hears exactly one `Up` or one `Cancel` for it,
  whatever ends the contact. The one exception is a close that preserves a failure, which
  tells nobody (§3).
- `Tap` follows an `Up` of a contact that never travelled past the hit slop of its pointer
  kind (`GestureSettings::exceeds_hit_slop(kind, delta)`) and that no other member held on
  its down (§4). The slop is latched by the first sample that exceeds it, so a contact that
  leaves and returns is not a tap. The latch reads every `Move` the binding admits for the
  contact, before the move is coalesced or resampled, and the position of the `Up`. A `Tap`
  has no bound on its duration: a long press that stays in place ends in a `Tap`.
- `Tap` does not depend on the arena's verdict: a region learns of a tap whoever won the
  contact. A drag reports `Down` and `Up` and no `Tap`.
- Every button is reported, in `buttons`.
- A region hears each event before the route's targets and the arena act on it: the `Down`
  before the route's dispatch of the down; the `Up` and the `Tap` after the motion the route
  is still owed, and before the route's dispatch of the up and the arena's sweep. A field that
  commits on losing focus has committed when the button under the tap runs.
- A region chooses the phase it acts on. The two this record builds act on `Tap`: a field
  drops focus, and a popup route pops (§5). So a drag that starts outside closes nothing, a
  press outside closes at its release whatever its length, and both origins end the same way
  (§6).
- A wheel, a pan-zoom session and a touchpad swipe open no contact and reach no region. A
  host action without a contact gets its own `TapOrigin` variant when a host first produces
  one; none is delivered as a pointer at an invented position.

### §2. One registry, owned by the binding

- `TapRegionRegistry` *(proposed, `flui-interaction`)* is created by the `GestureBinding` in
  its constructor and owned by it (`GestureBinding::tap_regions()`). The presentation's
  assembly passes the same `Rc` to the `BuildOwner` through the constructor that takes the
  focus manager, which gains the parameter, in both constructors of `PresentationState`
  (`assembly.rs:157`, `:462`). The signatures carry the hand-off: an owner of a presentation
  cannot be built without the registry of its binding. A detached `BuildOwner::new()` makes a
  registry of its own, as it makes a focus manager, bound to no binding; regions under it
  register and hear nothing. `LifecycleContext::tap_regions()` *(proposed, `flui-view`)* is
  infallible like `focus_manager()`.
- An entry is a `TapRegionId`, a `TapRegionGroup` and a `Weak` to the cell of the region's
  state, all fixed at registration. Both ids come from the registry's `IdMint`. The registry
  stores no callback and no consume flag: each is read from the cell when it is needed, so
  the registry holds no copy that a rebuild could leave behind.
- **A group belongs to the state that minted it.** `TapRegionRegistry::mint_group()` answers
  a `TapRegionGroup` or `IdExhausted`. A state that joins several surfaces (an opener and its
  menu, a field and its overlays) mints one in `create_state` and holds it for its life. A
  region given no group gets one of its own at registration. `TapRegion` registers in
  `create_state` with the group its view names and holds a guard whose `Drop` removes the
  entry; a view rebuilt with another group registers again as a new region. So a group never
  changes under a mounted region, and no holder of one has anything to refresh.
- `TapRegionGroup::maybe_of(ctx)` *(proposed)* answers the group of the nearest region above.
  The reader is a descendant of that region's state and does not outlive it, so the value
  holds for the reader's life.
- The registry is borrowed to copy identities out and never across a callback. A callback
  that registers or removes a region finds the registry free: registration answers its guard
  or `IdExhausted`. Callbacks run through `flui_foundation::panic::commit`; every region of a
  delivery is told, and the first panic resumes when the binding's own work for the event is
  done (`FirstPanic`).
- `RenderTapRegion` *(proposed, `flui-objects`)* is a proxy box whose `metadata()` is a
  `TapRegionMember` carrying its `TapRegionId`, and which joins the hits below it
  (`joins_hits_below`). It is on the path wherever the point is inside its box, whether or not
  its child takes the hit.
- `RenderTapRegionScope` *(proposed, `flui-objects`; view `TapRegionScope`, `flui-widgets`)*
  is a proxy box whose `metadata()` marks a scope. A down whose path passes a scope does not
  reach the regions the last paint drew under that scope (§3). It is how a modal surface
  keeps a press on it from the regions beneath it (§5).
- There is no surface widget and no surface render object.

### §3. A contact's answer is recorded once, at its down

```rust
// flui-interaction: what the closure of `dispatch_pointer_on` answers for a down
#[non_exhaustive]
pub enum DownHit {
    /// The tree could not be read: its layout is withdrawn or a frame phase holds it.
    Unanswered,
    Answered {
        path: HitTestResult,
        /// For an embedded surface: the render ancestors of its root that carry metadata,
        /// nearest first. Empty for the window.
        enclosing: SmallVec<[(RenderId, HitMetadata); 2]>,
    },
}
```

The record is a `TapContact` *(proposed, private to `flui-interaction`)*, held by the
binding's `CachedPointerRoute` through an `Rc`, as the route holds its `capture`. It lists the
members that hear the contact, each with its answer, inside or outside, and it holds whether
the contact is held for a consuming member, the slop latch of §1, the hold latch of §4, and
one state: open with the count of members that have heard the `Down`, or ended.

- **Membership comes from the answer of the hit test.** The marks are read inside the one
  closure that runs a down's hit test (`binding/mod.rs:1670`), so every later step,
  `keep_only` for a first click included, sees the path after the record is built. A region is
  on the path when its `TapRegionMember` is in `path` or in `enclosing`; a group is inside
  when one of its members is on the path.
- **An embedded surface is inside what surrounds it.** Its hit test starts at its root, so
  the runtime's closure reads `metadata()` up the render ancestors of that root and answers
  them as `enclosing`. A press on a view embedded in a menu is inside the menu, for a pointer
  as for the activation door of §6, which walks the same ancestors.
- **An unanswered down builds no record.** The route is admitted as it is today and no
  region hears the contact: a position that was never tested is not outside anything. The
  same holds when the registry is empty: no record, nothing allocated.
- **Liveness is read from the tree the hit test read, per member, when the record is built.**
  A member is live when the window shows its render object and no scope on the down's path
  hides it. "Shows" is the hit test's own gate, `PipelineOwner::shows(id)` *(proposed:
  `is_shown_box` of `crates/flui-rendering/src/pipeline/owner/hit_test.rs`, made public)*:
  placed by the last layout of every ancestor, drawn by the last paint of every ancestor,
  under no follower the last composite hid. A scope hides what is under it: its own
  ancestors, and every render object outside its subtree whose branch, at their nearest
  common ancestor, the last paint drew before the scope's
  (`PipelineOwner::painted_before(a, b)` *(proposed)*, read from the child orders the last
  paint recorded). What is inside the scope, or drawn over it, stays live: a menu open over a
  dialog still closes on a tap in the dialog. Neither read looks at `needs_layout`, so a
  region marked for layout by an earlier event of the same batch is still live, and neither
  reads a navigator, so a route pushed and not yet built covers nothing.
  `flui-interaction` sits below `flui-rendering`, so the
  cell answers through the `PipelineCell` and the render id its state holds, and the registry
  asks each entry once per contact. A member that is not live is not listed: it hears nothing,
  and its consume flag holds nothing. `TickerMode` is not read: it mutes animations, and a
  region under a paused ticker can be on screen.
- **The record lists members, not groups.** A group is read once, to answer each of its live
  members. Every later event of the contact goes to the listed members with the answer they
  were listed with. A region that mounts, or joins a listed group, after the down hears
  nothing of that contact; one that registers again under another group is a new region and
  hears nothing either, while its old entry is gone and is skipped (its `Weak` is dead). No
  second hit test runs, so a region that moved between the down and the up cannot flip the
  answer.
- **A down the binding refuses reaches no region.** A first click that no first-click box
  holds only brought its window forward: the binding refuses it before it takes a sequence or
  a target, and no region hears it. The same holds for a down refused because sequence
  identities are exhausted or the pointer cap has no room: its record is dropped with no
  member told, and a record no member has heard owes nothing. A first click a box does hold
  is a contact like any other, classified from the whole path.
- **A route cannot be taken out without its end.** `PointerSequences` removes a route in
  `detach`, in `drain`, and in `admit` when the pointer already had one. Each returns what it
  removed as a `Removed` *(private, `#[must_use]`)*, and the route inside is reached only
  through `Removed::end(self, end)`, which commits the end on the record before any callback
  and answers the route with the terminal that is owed, itself `#[must_use]`. The first end
  wins: the record is shared, and a second end finds it ended and owes nothing. So the
  compiler holds that no caller touches a removed route before it has named how the contact
  ended, and `unused_must_use` under `-D warnings` holds that the terminal is not dropped.
  `end` is the first thing a caller does with what it removed, so no callback runs between a
  removal and the commit of its end. The callers:

| What ends the contact | Removed by | The members that heard its `Down` hear |
|---|---|---|
| An up | `detach`; `finish_terminal_sequence`, from the terminal arm | `Up`, then `Tap` where §1 allows it |
| A cancel from the platform, a release whose position is not finite | `detach`; `finish_terminal_sequence`, from the terminal arm | `Cancel` |
| A second down on the same pointer; eviction at the pointer cap | `detach`; `finish_terminal_sequence`, from `supersede` | `Cancel` |
| A lost capture | `detach`; `finish_terminal_sequence`, from `drain_capture_losses` | `Cancel` |
| A window that lost focus, a removed device, a withdrawn surface | `detach`; `finish_terminal_sequence`, entered with a synthesized cancel | `Cancel` |
| A route replaced at admission, by a contact a callback admitted for the same pointer while this down was in dispatch | `admit`, in the down's arm | `Cancel` |
| A lifecycle pause | `drain`; `clear_all_pointer_state_capturing_panic` | `Cancel` |
| A closing presentation | `drain`; `retire_closed` | `Cancel` |
| A close that preserves a failure (`CloseMode::PreservingFailure`) | `drain`; `retire_closed` | nothing |

- **A region is told wherever an arena member is told.** On a lifecycle pause the route's
  targets hear nothing and the arena tells its members; a region hears `Cancel` there. A close
  that preserves a failure tells no arena member and no region. The rustdoc that calls the
  pause path silent (`cancel_active_pointers`, `binding/mod.rs:1328`) is rewritten with the
  code: silent for the route's targets.
- **An end during the delivery of the down.** The members are told the `Down` one at a time,
  and a callback can end the contact: a second down on the pointer, a lost capture, an
  eviction. That end is delivered at once, as `Cancel`, to the members counted as having heard
  the `Down`, the one whose callback is running among them. The delivery in flight then finds
  the record ended and tells no further member. A member that had not heard the `Down` hears
  nothing of the contact.
- A claimed hand-off (ADR-0208 §2 rule 5) ends no contact. The route's other targets hear
  `Cancel(Claimed)`; a region hears nothing then, and the contact's own end later.

### §4. Consuming an outside tap is a hold, and who admits a hold

For a down outside a live member that consumes, the binding joins the contact once, as a hold
(`ArenaMembership::holding_contact`), before the route's dispatch of the down and so before
`arena().close(pointer)`. The consume flags are read when the record is built, before any
callback, so a callback that panics or rebuilds cannot change whether the contact is held.

- The members without a motion role lose or are refused, a tap, a double tap, a long press
  and a `Sequenced` hold among them; a successor fails with its hold
  (`sequenced_successor_fails_with_its_hold`). No detector under the tap acts.
- A member with a motion role competes as its own row of the table says, and takes the contact
  from the hold. Its claim cancels the other `Listener`s of the route, as it does with no
  region present.
- The hold claims nothing and has no feeder. Alone, it wins by default and no `Listener` is
  cancelled: a selection drag in a field under an open menu still runs.
- A contact is one entry of the arena, so the hold is for the contact whatever its buttons.
  Whether a surface consumes is its region's flag: a menu sets it from the convention of its
  platform (`PlatformConvention`), and this record fixes no platform's value.

This replaces the sentence of ADR-0208 §2 rule 4 that names the moving scrollable as the one
producer of a hold. The rest of rule 4 stands. A hold is admitted by:

1. a scrollable touched while it moves (`HoldGestureRecognizer`);
2. a double tap, for a bounced second down, so that no tap wins the bounce;
3. the binding, for a contact whose down is outside a live consuming region.

The row this adds to the ownership table of ADR-0208 §1:

| Member \ topology | Orthogonal ancestor scroll | Same-axis ancestor scroll | No competitor |
|---|---|---|---|
| Consuming region, outside contact | holds on the down: members without a motion role lose or are refused; the scroll and any other moving member compete by their own rows, and the winner takes the contact from the hold | same | holds until release; claims nothing, so no `Listener` on the route is cancelled |

**A contact another member holds is no tap, for a detector and for a region.** The arena
answers, to its own crate, whether a member other than a given one holds a contact on its
down. The binding asks once per contact, after the route's dispatch of the down and before the
arena closes for the contact, when every hold has joined, and latches the answer on the
`TapContact`. A latched contact reports `Down` and `Up` and no `Tap`. So a down that stops a
fling is no tap, and neither is a bounce. The binding's own hold is left out by identity: it
stops detectors, and the region still hears the tap it consumed. The scrollable tells the
registry nothing.

### §5. Groups, scopes and the two forms of a popup route

- A down inside any member of a group is inside every member.
- **A popup route is in one of two forms, and builds one way to dismiss it by a pointer.**
  - *Modal*, the form a route has today and the one a dialog or a sheet keeps. Its entry is
    the barrier and the page inside a `TapRegionScope`. The barrier absorbs every pointer
    under the page, and a tap on it pops the route when it is dismissible. A down anywhere on
    the entry passes the scope, so no region beneath the route hears it, in this navigator or
    in one that encloses it, and a consuming region under a dialog holds nothing in the
    dialog. A surface drawn over the dialog, a menu opened from it, is not beneath it and
    still hears.
  - *Dismissed outside*, for a menu or a popover. `PopupRoute::dismiss_outside(group)`
    *(proposed, `flui-widgets`)* answers the route in this form, a type without the barrier's
    setters, so a route that describes both does not compile. Its entry is the page in a
    `TapRegion` of `group`, with no barrier, no absorber and no scope. An outside `Tap` pops
    the route through its `PageHandle`; the region consumes when the route says so. What is
    under the menu scrolls, hovers and takes a secondary click as it does with no menu.
- `ContextMenuArea` moves to the second form in the change that builds it, with the group its
  state reads from above or mints. A press on the opener of an open menu is then inside the
  menu (the opener's region and the menu share the group), and a menu opened from a field is
  inside the field.
- **A route's assistive side does not change.** A route in either form is modal to assistive
  technology as it is today: the entries beneath are hidden, the focus scope keeps keys, and
  the dismiss node stays where the platform convention publishes one. In the second form that
  node takes no pointer. Its click is an activation outside the route's region: the region
  hears it and pops the route, and the node's own handler pops through the same `PageHandle`,
  which refuses a second pop. So no activation reaches what is under an open route popup, and
  the door of §6 otherwise serves the regions with nothing modal above them: a field, an
  overlay entry.
- A field's own overlays are inside it. The selection handles and the selection toolbar are
  overlay entries outside the field's render subtree. The field's state holds the field's
  group (§2), and each overlay entry it owns that takes a hit reads the group from that state
  when it builds and wraps its content in a `TapRegion` of it. Liveness is per member, so a
  field a page covers hears nothing even while one of its overlays is still shown.

### §6. An accessibility activation passes one door

```rust
// flui-protocol, beside the enum, so the match needs no wildcard
impl SemanticsAction {
    /// Whether the action is what a tap or a long press on its node does.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn is_activation(self) -> bool { /* one arm per variant */ }
}

// flui-view
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationOutcome {
    /// The handler was invoked.
    Invoked,
    /// A consuming region outside the target took the activation; the handler was not invoked.
    Consumed,
}

/// Resolves `request`, classifies it and tells the regions. Runs no handler.
pub fn classify_semantics_action(
    pipeline: &PipelineCell,
    regions: &TapRegionRegistry,
    request: SemanticsActionRequest,
) -> Result<ClassifiedActivation, SemanticsActionError>;

#[must_use]
pub struct ClassifiedActivation { /* the invocation, the outcome, the first panic */ }

impl ClassifiedActivation {
    /// What was decided, before any callback ran.
    pub fn outcome(&self) -> ActivationOutcome;
    /// Whether a region's callback panicked.
    pub fn region_panicked(&self) -> bool;
    /// Invokes the handler unless the activation was consumed, then resumes the first panic.
    pub fn finish(self) -> ActivationOutcome;
    /// Drops the invocation without invoking it, then resumes the first panic.
    pub fn abandon(self);
}
```

- **An activation is `Click` or `ShowContextMenu`.** They are what a tap and a long press do,
  the two actions Flutter's regions hear (`tap_region.dart:241`). `is_activation` is `false`
  for every other action: `Focus`, `Blur`, the value and selection actions, `Expand`,
  `Collapse`, `Increment`, `Decrement`, `CustomAction`, the scroll actions and the tooltip
  actions. Such an action tells no region and runs. A focus request aimed at one field closes
  no popover over another, and a consuming region stops no `SetValue`. A variant added to the
  vocabulary does not compile until it has an arm.
- **The door is two steps, held by a type.** `classify_semantics_action` resolves, classifies
  and tells the regions; `ClassifiedActivation::finish` is the one place that invokes.
  `SemanticsActionInvocation::invoke` joins `disallowed-methods` in `clippy.toml`, and that
  call carries the one `#[expect]` with its reason.
  `PresentationState::dispatch_semantics_action`, which the hosts and the development agent
  reach, calls the first step, checks again that the presentation is not closing, and calls
  `finish`, or `abandon` and answers `PresentationClosed`. A region's callback that closes
  the presentation therefore runs no handler.
- **Classification is by render ancestry, in both directions.** The resolved invocation
  carries the render object of its node: the one that formed a boundary node, or the host of
  a region node. A group is inside when a member's `RenderTapRegion` is an ancestor of that
  render object, or has it as an ancestor (a region below a node its descendants merged
  into). The walk up from the target reads the same `metadata()` a hit path carries, the
  scopes among it, and liveness is the rule of §3 with those scopes. No pointer is
  synthesised and no rectangle is consulted. An unbound node has no render object and is not
  classified.
- **A region hears the three phases of a tap.** `Down`, `Up` and `Tap`, in that order, with
  origin `TapOrigin::Semantics` and no buttons, each to every live member before the next. A
  region that acts on `Down` and one that acts on `Tap` both act, as they do for a pointer,
  so a consuming region that closes on either closes on the activation it consumed, and the
  next activation runs.
- **Order, and a panic.** Whether the activation is consumed is decided from the consume
  flags before any callback runs. Then every region is told, then the handler is invoked
  unless the activation is consumed, and the first panic of either resumes afterwards. A
  region callback that panics changes neither who is told nor whether the handler runs, and
  the caller can read both facts before the panic resumes.
- **What each caller reports.**
  - A host has no reply channel. `apply_accessibility` answers handled for both outcomes: the
    application took the request, so the drain counts it as invoked, the recording stores
    `Handled`, and the native default does not run. The outcome goes to a `tracing` event.
  - The development agent answers `Consumed` as a tool error with the code `consumed`
    *(proposed, a value of the open union `ErrorCode`)*, `retry: soon` and an effect of kind
    `incidental`: the regions ran, the element's handler did not. A reader built on an older
    schema reads the code as `platform` (ADR-0342 §1), so the change is additive: it bumps
    the protocol's minor version and adds its golden schema. `EffectKind` keeps its four
    values, and an `Ok` of the act call still means the action reached the element's handler.
  - Before `finish`, the agent sets its panic answer from the two reads: a region's callback
    panicked, with whether the handler is about to run, or the handler is about to run alone.
    A panic of a region is not reported as the handler's.
- **A keyboard activation is not classified.** It has no position. Keeping keys inside a
  popup is the focus scope of its route.

### §7. The doors a test uses

A pointer case runs through `flui_testing::scenario::Tester`. An activation case runs through
`Tester::try_semantics_action` (`crates/flui-testing/src/scenario/tester.rs:751`), which
reaches `PresentationState::dispatch_semantics_action` through the window's agent and answers
a consumed activation as `TestError::Agent` with the code of §6. Every `ActionName` but
`Click` and `ShowContextMenu` reaches the branch that classifies nothing.

`flui_testing::a11y::invoke_semantics_action` stops resolving and invoking by hand. It takes
the registry of the presentation its caller holds, as `Harness::focus_manager` reads the focus
manager, calls the two steps of the door, and answers a consumed activation as
`InvokeActionError::Consumed`. So a `Harness` or `LaidOut` case sees what the production door
does, and `invoke()` has one caller. No new case lands on `Harness` or `LaidOut`; they move
with the migration of ADR-0400.

### Consequences

- Good, because the inside-or-outside answer of a contact is one value per member, written
  once from the path the driver produced, and no geometry enters it.
- Good, because an open menu changes what a tap under it does and nothing else: a scroll, a
  drag, a hover and a raw `Listener` behave as they do without the menu.
- Good, because liveness and the hit test read one tree at one instant, and neither reads the
  navigator.
- Good, because a route has one pointer dismissal by construction, and a dialog keeps what
  is under it out of reach.
- Good, because the rule "a contact held on its down is no tap" has one owner, the arena, for
  detectors and for regions.
- Bad, because a widget that acts on a raw `Listener`'s `Up` is not stopped by a consuming
  region. Such a widget is a detector written by hand; `GestureDetector` is the form a
  consuming region stops.
- Bad, because `ContextMenuArea` changes behaviour: what is under an open context menu now
  scrolls and hovers, and its tests of the barrier move to the region.
- Bad, because a route popup stays modal to assistive technology while a pointer reaches
  what is under a menu. That is how the platforms' own menus read to a screen reader.
- Bad, because the binding's down path gains work when a region is mounted: one pass over the
  path, and one walk to the root for each registered region.
- Bad, because `flui-rendering` gains two public predicates, and the closure of
  `dispatch_pointer_on` changes its return type, which every host's call follows.
- Neutral, because a region reacts on `Tap` or on `Down` by its own choice, and both origins
  deliver both.

### Confirmation

The compiler and clippy:

- A removed route is reached only through `Removed::end`, and the terminal it answers is
  `#[must_use]`.
- `SemanticsAction::is_activation` has one arm per variant under
  `#[deny(clippy::wildcard_enum_match_arm)]`.
- `SemanticsActionInvocation::invoke` is a disallowed method outside
  `ClassifiedActivation::finish`.
- The registry's entry type has no field for a callback or a flag, and a route in the
  dismissed-outside form has no barrier setter.
- The constructor of a presentation's `BuildOwner` takes the registry.
- `wire_schema` refuses a value added to `EffectKind` and accepts one added to `ErrorCode`.

Tests, by name. Each row is a failure a design of this behaviour allows:

| Failure | Ruled out by |
|---|---|
| An action without a class, or a class wider than a tap | `is_activation`'s match; `every_semantics_action_has_a_tap_class` pins the two lists over `SemanticsAction::ALL`; `an_action_that_is_no_activation_reaches_no_region_and_runs` (rows: `Focus`, `SetValue`, `Expand`, `ScrollIntoView`) |
| A stopped activation reported as run or as a missing node, or decided by a panic | `ActivationOutcome`; `a_consumed_outside_activation_does_not_run_its_action`, `a_consumed_outside_activation_is_reported_as_consumed` (the dispatch's result, the agent's error code and effect, a host's recorded outcome), `a_panicking_region_callback_still_decides_the_activation`, `a_panicking_region_callback_is_not_reported_as_the_handlers` |
| A region that acts on the down never closing on an activation | `a_region_that_acts_on_down_closes_on_an_activation` |
| A presentation closed by a region's callback still running the handler | `a_presentation_closed_by_a_region_callback_runs_no_handler` |
| Tests on a door applications do not have | §7; `the_harness_door_consumes_as_the_runtime_door_does` |
| A region live when it is not on screen, or dead when it is | `a_region_on_a_covered_page_hears_no_outside_tap`, `a_region_on_a_branch_that_is_not_shown_hears_no_outside_tap`, `a_region_under_an_offstage_parent_hears_no_outside_tap`, `a_region_marked_for_layout_at_the_down_still_hears`, `a_down_before_a_pushed_route_is_built_is_classified_by_the_frame_on_screen`, `a_covered_field_hears_nothing_through_its_overlays` |
| A region under a modal surface hearing, or holding, a press inside it | `a_tap_in_a_dialog_reaches_no_region_beneath_it` (rows: the same navigator, a dialog of an enclosing navigator, a consuming region beneath), `a_menu_over_a_dialog_closes_on_a_tap_in_the_dialog` |
| Two ways to dismiss one popup, or a menu that freezes what is under it | the route's two types; `an_open_menu_absorbs_no_pointer_beneath_it` (a scroll, a hover, a secondary click), `a_press_outside_a_menu_closes_it_at_release_whatever_its_length`, `a_field_under_its_own_popup_still_hears_a_tap_outside_both` |
| An opener or a field outside its own popup or overlay | `a_tap_inside_a_popup_is_inside_its_opener`, `a_press_on_the_opener_of_an_open_menu_is_inside_the_menu` (rows: a region above the opener, none), `pressing_a_selection_handle_is_inside_the_fields_region`, `tapping_the_selection_toolbar_is_inside_the_fields_region` |
| Membership read from a pruned, an empty or a partial path | `a_first_click_inside_a_region_is_inside_it`, `a_click_that_only_activates_its_window_reaches_no_region`, `a_down_the_tree_could_not_answer_reaches_no_region`, `a_press_on_an_embedded_view_is_inside_the_region_around_it` (a pointer and an activation) |
| A contact that ends unheard or twice | `Removed::end`; `a_contact_that_ends_without_an_up_reports_cancel_once` (one row per row of §3's table), `a_contact_ended_from_a_down_callback_reports_its_terminal_once`, `an_up_is_classified_against_the_path_of_its_down` |
| A region that hears part of a contact | `a_region_mounted_during_a_contact_hears_nothing_of_it` (rows: its own group, a group the record lists, a region registered again under another group) |
| A rebuilt region acting on what it was first built with | the entry type; `a_rebuilt_region_uses_its_new_callback_and_consume_flag` |
| A down that stops a fling reported as a tap | `a_contact_held_on_its_down_reports_down_and_up_but_no_tap` (rows: a scrollable touched while it moves, a double tap's bounced down) |

The rest of the decision:

- Classification: `a_tap_on_an_overlay_above_a_region_is_outside_it`,
  `a_tap_on_an_empty_part_of_a_region_is_inside_it`,
  `a_tap_on_a_second_field_is_outside_the_first`,
  `a_tap_inside_a_group_member_is_inside_every_member`.
- Phases: `a_drag_that_starts_outside_reports_down_and_up_but_no_tap`,
  `a_contact_that_leaves_its_slop_and_returns_is_no_tap` (touch and mouse),
  `a_secondary_button_outside_is_reported_with_its_button`.
- The hold: `a_consumed_outside_tap_reaches_no_detector` (the region hears its `Tap`, no
  detector acts), `a_drag_that_starts_outside_a_consuming_region_still_scrolls`,
  `a_consumed_outside_tap_cancels_no_listener`, and the row "consuming region, outside
  contact" in `assert_ownership_table`.
- Activations: `a_screen_reader_activation_is_classified_by_ancestry`,
  `an_activation_of_a_merged_node_above_a_region_is_inside_it`,
  `a_screen_reader_activation_is_classified_once`.
- Containment: `a_panicking_outside_callback_leaves_the_registry_usable`.
- Cost: a scenario of `flui_testing::perf::Baselines`, a down, a move and an up with no
  region mounted, holds zero allocations for the registry, and one with a region holds none
  per move.
- `harness_tap_region_marks_its_hit_entry_and_joins_the_hits_below` and
  `harness_tap_region_scope_marks_its_hit_entry` are the render objects' harness rows.

An outside tap from touch, mouse and stylus on each host, and a first click on an inactive
macOS window, are runs owed on devices: rows of `crates/flui-native/platform-parity.toml`.

## Pros and cons of the options

### 1. A registry in the binding, a record per contact, a hold, one door

- Good, because the binding is where the hit path of a down already is, unpruned, and where
  every end of a contact already passes.
- Good, because `RenderObject::metadata()` and `joins_hits_below` exist, and a hit entry
  carries its render id.
- Good, because the consuming region reuses an accepted arena rule (ADR-0208 §2 rule 4) and
  the default win's "claims nothing" (rule 5), with no new arena concept.
- Good, because one registry per presentation needs no ancestor lookup and no wrapper around
  the application, and a test mounts a region with no scaffolding.
- Bad, because the binding's down and each remover of a route gain a step, and the hit
  closure's return type changes.
- Bad, because the activation route needs two public items, an outcome and an error code, in
  four crates.

### 2. A surface render object that caches hit results

- Good, because the whole feature is two render objects and no binding change.
- Good, because a subtree can scope its own regions with a nested surface.
- Bad, because it needs the hit path inside a pointer handler, which the protocol does not
  carry: a change to the behaviour of `flui-rendering`, a frozen crate.
- Bad, because Flutter's surface handles a down and an up only (`tap_region.dart:354`): a
  region that heard a down hears nothing when the contact is cancelled.
- Bad, because an application has to be wrapped, and a region outside every surface registers
  nowhere and hears nothing (`TapRegionRegistry.maybeOf`, `tap_region.dart:579`).
- Bad, because the surface is a second owner of "the hit path of this contact", beside the
  binding's route.

### 3. A global pointer listener that tests rectangles

- Good, because it needs nothing new: a `Listener` and `presented_placement`.
- Bad, because it is wrong under an overlay, a clip or a transform: a tap on a dialog that
  covers the region is inside its rectangle (`a_tap_on_an_overlay_above_a_region_is_outside_it`).
- Bad, because a rectangle has no group: the button that opened a popup is outside the
  popup's bounds. Compose's popup tests its own window's bounds
  (`PopupLayout.onTouchEvent`), and a click on the opening button dismisses the popup and
  opens it again ("More information").

### 4. Classify at the down and at the up, act where they agree

- Good, because a press that starts inside and ends outside, or the reverse, dismisses
  nothing. The HTML Standard stores the popover under the `pointerdown` and hides only when
  the popover under the `pointerup` is the same one.
- Good, because the opener counts as inside by a rule, as the invoker of a popover does there.
- Bad, because it needs a second hit test at the up. A region that moved, mounted or left
  between the two events changes the answer, and a menu that closes on the down is gone when
  the up is tested.
- Bad, because FLUI reaches the same result without it: a contact that travels past its slop
  is no tap wherever it ends, the up is classified against the path of the down, and the
  popup of §5 acts on `Tap`, which is this option's timing. The second test would add cost
  and a second answer for the same contact.

### 5. Consume by claiming the contact

- Good, because it is one line: Flutter adds a member and resolves it accepted
  (`tap_region.dart:403`).
- Good, because nothing under an open menu moves, which a modal surface wants. A modal
  surface has the barrier for that (§5).
- Bad, because a claimed hand-off sends `Cancel(Claimed)` to every other `Listener` on the
  route (ADR-0208 §2 rule 5) and makes every moving member lose: a scroll that starts outside
  the menu does not scroll, and a selection drag in a field under it stops at the down. That
  is the driver "an open menu does not freeze what is under it" broken.
- Bad, because the hold's member is fed by no route target, so a claim has no owner to hand
  the contact to.

### 6. Liveness from the navigator

- Good, because the navigator already knows which page is current.
- Bad, because Flutter's first form, a navigator observer, missed shell routes and branch
  switches and left stale regions (flutter/flutter#155297's thread).
- Bad, because its present form reads `ModalRoute.isCurrentOf` when the render object is
  built and drops the outside callbacks of a region whose route is not current
  (`tap_region.dart:576`). A region on the page under its own popup route is such a region,
  so a field under its own menu hears no outside tap.
- Bad, because `PageHandle::is_current` asks one navigator. A region on the current page of
  a nested navigator stays live under a dialog of the navigator around it, unless every
  enclosing page is walked, and an overlay entry outside every page has none to ask.
- Bad, because history is written at the push and the popup is built a frame later. A down
  between the two is classified against a page that is on screen and no longer current.

### 7. A tap from the arena's winner

- Good, because "tap" would mean one thing for a detector and a region.
- Bad, because a region would hear no tap when a detector under the pointer won, and a tap
  on a button outside a menu is the case a region exists for.
- Bad, because a region would hear no tap where no detector is on the path at all.

### 8. The barrier for every popup route, regions for the rest

- Good, because nothing in the navigator changes, and Flutter's `showMenu` and
  `DropdownButton` still work so: `_PopupMenuRoute` is a `PopupRoute` whose barrier is
  dismissible (`popup_menu.dart:929`, `:1004`).
- Good, because a route popup needs no group: the barrier takes the press on the opener.
- Bad, because the barrier absorbs everything under a menu. Nothing scrolls, no neighbour
  menu opens on hover, and a secondary click elsewhere closes one context menu without
  opening the next. Flutter moved its menus off the route for this: `RawMenuAnchor` is an
  overlay with a `TapRegion` (`raw_menu_anchor.dart:854`).
- Bad, because the barrier always consumes. A platform whose menus let the closing click
  through cannot be followed.
- Bad, because a menu would dismiss by a barrier when it is a route and by a region when it
  is an overlay entry, two behaviours for one widget family.

### 9. A region and no barrier for every popup route

- Good, because a route has one form.
- Bad, because a dialog is modal: nothing under it may scroll, hover or take a drag, and a
  consuming region stops detectors only.
- Bad, because every dialog would need a group and a consume flag to rebuild what the barrier
  gives it.

### 10. Classify an activation by the centre of its node

- Good, because it reuses the pointer route whole. Flutter does it: it listens for the `tap`
  and `longPress` semantics actions, hit-tests the centre of the node's rectangle and calls
  the down callbacks with a synthetic `PointerDownEvent` (`tap_region.dart:240`, `:241`).
- Bad, because the centre of a node can lie under another surface, outside a clip or off
  screen, and the answer is then about some other object.
- Bad, because it cannot stop the action: the comment at `tap_region.dart:235` records that
  `consumeOutsideTaps` does not stop a semantics action.
- Bad, because a pointer at an invented position is what the status-bar defect was
  (#175606).

### 11. Hide what is outside a consuming region from assistive technology

- Good, because an activation outside is then unreachable and nothing needs classifying. A
  route popup already works so (§5).
- Bad, because a region that does not consume, a field, would hear nothing of an activation
  elsewhere: a screen reader's tap on a button would leave the field focused where a
  pointer's tap drops it.
- Bad, because hiding is a fact of the semantics tree, built per frame from an overlay
  entry's plan. A region is not an entry, so each consuming region would add a second
  producer of hidden subtrees to the frozen pipeline.
- Bad, because a consuming overlay entry would trap a screen reader with no dismiss node
  unless every such surface published one.

### 12. A new `EffectKind` for a stopped activation

- Good, because the reply would say what happened in the field built for it.
- Bad, because `EffectKind` is closed: a value added to it is a break (ADR-0342 §1), listed in
  `BREAKING` with its ADR, and a client built on an older minor fails to decode the whole
  reply.
- Bad, because a stopped activation did not run its element's action, and the act call's `Ok`
  means that it did (`crates/flui-runtime/ARCHITECTURE.md`, the agent's section). An error
  with an open code says it without a break.

## More information

Flutter, `flutter/flutter@f452c9e27c91f76dd73ca2dceeee52d647147d54`,
`packages/flutter/lib/src/widgets/tap_region.dart`:

- `:354` handles `PointerDownEvent` and `PointerUpEvent` and nothing else; `:363` classifies an
  up against the result cached for the entry of the down (`:312`).
- `:403` consumes by adding a member to the arena and resolving it accepted.
- `:240` listens for the `tap` and `longPress` semantics actions only, hit-tests the centre of
  the node's rectangle and calls the down callbacks with a synthetic `PointerDownEvent`. The
  comment at `:235` records that `consumeOutsideTaps` cannot stop a semantics action.
- `:576` gates the outside callbacks and the consume flag on `ModalRoute.isCurrentOf`.

The same commit, menus: `widgets/raw_menu_anchor.dart:235` (`consumeOutsideTaps = false`),
`:854` (the menu panel in a `TapRegion`), `:568` (an ancestor's scroll closes the menu);
`material/menu_anchor.dart:261`, `:3864`; `material/popup_menu.dart:929`, `:1004` (the route
form, with a dismissible barrier).

Flutter's tracker, read 2026-12-08:

| Thread | What it records | Where this decision answers it |
|---|---|---|
| [#138190](https://github.com/flutter/flutter/issues/138190) | `onTapOutside` fires on the down only, so a drag that starts outside a focused field unfocuses it | §1: the phase; a field acts on `Tap` |
| [#136706](https://github.com/flutter/flutter/issues/136706), [#139555](https://github.com/flutter/flutter/issues/139555) | A region saw only the primary button; a menu opened by a secondary click did not close on a secondary click outside | §1: every button is reported |
| [#175606](https://github.com/flutter/flutter/issues/175606), [#177992](https://github.com/flutter/flutter/issues/177992) | The iOS embedder answers a scroll-to-top with a fake touch at the origin; on iPadOS 26.1 a tap near the top edge then arrives twice, and overlays close as they open | §1: a host action without a contact is never a pointer at an invented position |
| [#135327](https://github.com/flutter/flutter/issues/135327) | The click that closes a menu also runs the handler beneath it | §4: the hold |
| [#128317](https://github.com/flutter/flutter/issues/128317) | A region around a dropdown cannot cover its menu, which is a route outside the subtree | §5: the route's group |
| [#112924](https://github.com/flutter/flutter/issues/112924) | A tap on blank space inside a region is not inside it when the child takes no hit | §2: the region is on the path wherever the point is inside its box |
| [PR #155297](https://github.com/flutter/flutter/pull/155297) | Outside taps reached regions on other routes; the observer form missed shell routes and branch switches | §3: liveness; §5: the scope of a modal route |
| [PR #183093](https://github.com/flutter/flutter/pull/183093) | With semantics on, a web click became a semantics action and passed the regions by; the fix hit-tests the node's centre, cannot stop the action, and a reviewer asked whether a tap can then be handled twice | §6 |
| [#144221](https://github.com/flutter/flutter/issues/144221) | A tap that stops a fling does not reach the child under the finger; the tap handler around the scrollable runs instead | §4: a held contact is no tap, for a detector (`hold_on_down_beats_tap_and_long_press_not_drag`) and for a region |

Compose, `androidx/androidx` branch `androidx-main`,
`compose/ui/ui/src/androidMain/kotlin/androidx/compose/ui/window/AndroidPopup.android.kt`,
`PopupLayout.onTouchEvent`, read 2026-12-08 without a commit pin: the outside test is
`ACTION_DOWN` outside the popup window's `width` and `height`, or `ACTION_OUTSIDE`. The report
of the opening button is a forum thread, not a tracker entry
(<https://slack-chats.kotlinlang.org/t/15971978/i-have-a-button-that-opens-a-popup-when-i-click-on-the-butto>).

SwiftUI has no outside-tap primitive. Its own presentations record the consume defect: a tap
outside an open `Menu` dismisses it and runs the control under the tap
(<https://developer.apple.com/forums/thread/709795>), and a tap outside a `confirmationDialog`
on iPad does the same (<https://developer.apple.com/forums/thread/720480>, FB11813464).

The HTML Standard, "Popover light dismiss"
(<https://html.spec.whatwg.org/multipage/popover.html#popover-light-dismiss>): the "popover
pointerdown target" is set at `pointerdown` and compared at `pointerup`; "topmost clicked
popover" counts a click on a popover's invoker as a click on the popover; no event is kept
from what is under the popover.

Revisit when a host first produces an action without a contact, when the pipeline carries the
hit path to a handler for another reason, which would reopen option 2, or when a menu needs
assistive technology to reach what is under it, which would reopen the route's assistive side
in §5.
