# ADR-0424: A tap is classified against the regions on the path of its down, by the binding

- **Status:** Accepted (2026-12-09)
- **Date:** 2026-12-08
- **Supersedes:** [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) §2 rule 4 only (who admits a hold); [ADR-0020](ADR-0020-transition-modal-route-seam.md) §6 only for a route dismissed outside (the sentence that every `ModalRoute` builds `Stack[barrier, page]`)
- **Related:** [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) (§2 rule 4,
  who admits a hold, is superseded by this record; §1's
  ownership table gains one row, stated in §4 here; rule 5 and the other rows stand) and
  [ADR-0251](ADR-0251-touchpad-pan-enters-the-gesture-arena.md), which already amends that
  table (see "Open questions");
  [ADR-0207](ADR-0207-host-input-boundary-and-timeline.md) (a contact, its sequence, an
  embedded surface);
  [ADR-0020](ADR-0020-transition-modal-route-seam.md) (§6, the entry of a modal route: kept
  for the modal form of §5; the sentence that every `ModalRoute` builds `Stack[barrier, page]`
  is superseded for the second form by §5);
  [ADR-0079](ADR-0079-keyboard-activation-and-focus-for-assistive-technology.md) (Escape pops
  a dismissible route: kept, and "dismissible" covers both forms of §5);
  [ADR-0226](ADR-0226-semantics-reading-order-and-sibling-barriers.md) (what a route hides
  from assistive technology: kept in both forms);
  [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (§2, a popup
  is a pageless route that owns its dismissal, and §3, `PageHandle::push_popup(PopupRoute<T>)`:
  both kept, §5);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) and
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (state is
  committed before a callback runs, and the first panic is kept);
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (owner-thread state); [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (ids);
  [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (the rung each rule takes);
  [ADR-0342](ADR-0342-a-value-added-to-a-closed-union-breaks-the-agent-protocol.md) and
  [ADR-0080](ADR-0080-agent-protocol-desktop-contract.md) (the agent's unions and its
  `may_have_run` effect);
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
What a render object can do is mark its entry: `Targets::metadata` of `RenderObject::targets` is a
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
| A down's arm runs in this order: the cancellation of a contact the pointer already had, the hit test, the refusals, `admit`, the route's dispatch of the down, the arena's close for the pointer. Every step after the hit test names the contact by its `PointerId` | `binding/mod.rs:1656` to `:1797` |
| `PointerSequences` removes a cached route in three functions: `detach` (one contact, answers an `Option`), `drain` (all, answers a `Vec`) and `admit`, which drops whatever route its pointer already had. `CachedPointerRoute` derives `Clone` and shares its per-contact state by `Rc` (`capture`) | `crates/flui-interaction/src/binding/pointer_sequences.rs:42`, `:425`, `:431`, `:441`; `binding/mod.rs:2333`, `:1262`, `:2757`, `:1779` |
| A detached route with a contact reaches `finish_terminal_sequence` with its terminal event, from the terminal arm, `supersede` and `drain_capture_losses`. `abandon_detached_sequence` runs only where no route was cached. The two callers of `drain` deliver no event to a route; on a lifecycle pause the arena still tells its members (`abandon_all`), and a close that preserves a failure tells none | `binding/mod.rs:1888`, `:2375`, `:2573`, `:2587`, `:2617`, `:1252`, `:2753` |
| A close asked for from inside a dispatch withdraws the arena and the router at once and retires the rest when the outermost dispatch returns. Until then the binding delivers nothing to a route (`withholds_delivery`). The retirement reads once whether it preserves a failure, which an ordinary close does from its first held panic on, and drains the arena in that mode | `close_with_mode` (`binding/mod.rs:1236`), `crates/flui-interaction/src/binding/close_coordinator.rs:40`, `binding/mod.rs:2835`, `:1276` |
| A callback of one event can dispatch another: the binding guards a contact being retired (`try_retire`) and expects contacts admitted from inside a cancellation | `binding/mod.rs:1737`, `:2570` |
| A first click is hit-tested, then its path is cut to the first-click box and its subtree before the route is resolved; one with no such box is refused before it takes a sequence or reaches a target | `binding/mod.rs:1696` to `:1712` |
| The closure a down is hit-tested with returns a `HitTestResult` and nothing else. When the tree cannot answer (its layout is withdrawn, or a frame phase holds it) the runtime logs and returns the empty result, which the binding cannot tell from a miss. When a render object's hit-test hook panics, its subtree is missing from the path, and the closure returns that path and keeps the panic for later | `binding/mod.rs:881`; `crates/flui-runtime/src/ui_runtime/input.rs:902`, `:909`; `ViewHitTest`, `crates/flui-runtime/src/renderer_binding.rs:56`, `:350` |
| A down on an embedded surface is hit-tested from the surface's root, a subtree of the same render tree, so its path holds nothing above that root | `crates/flui-runtime/src/presentation/embedded_surfaces.rs:103`; `PipelineOwner::hit_test_from`, `crates/flui-rendering/src/pipeline/owner/hit_test.rs:82` |
<<<<<<< HEAD
| The hit test's own gate for "the window shows this box" reads the last layout's placements, the last paint's child order and the last composite's hidden followers. It does not read `needs_layout`, and it is private. The public reads of what the window shows, `PipelineOwner::presented_placement` and `presented_nodes`, both pass `shows_in_picture`, which answers no for a node awaiting layout. The child order of the last paint is private | `is_shown_box`, `hit_test.rs:100`; `crates/flui-rendering/src/pipeline/owner/placement.rs:57`, `:104`, `:117`; `crates/flui-rendering/src/pipeline/owner/presented.rs:77` |
=======
| The hit test's own gate for "the window shows this box" reads the last layout's placements, the last paint's child order and the last composite's hidden followers. It does not read `needs_layout`, and it is private. The public reads of what the window shows, `PipelineOwner::presented_placement` and `presented_nodes`, both pass `shows_in_picture`, which answers no for a node awaiting layout. The child order of the last paint is private | `is_shown_box`, `hit_test.rs:100`; `crates/flui-rendering/src/pipeline/owner/placement.rs:50`, `:97`, `:110`; `crates/flui-rendering/src/pipeline/owner/presented.rs:77` |
>>>>>>> origin/main
| A render object can publish its own `RenderId` to the state that built it: `SubtreeAnchor` is written on attach and cleared on detach | `crates/flui-objects/src/proxy/subtree_anchor.rs:68` |
| Every modal route builds one overlay entry, a `Stack` of its barrier and its page. A route that is not opaque hides the entries beneath it from assistive technology, and its dismissible barrier publishes a dismiss node under the mobile and macOS conventions | `modal_route.rs:1007`, `:48`, `:1584` |
| A `PopupRoute` sets its barrier with `barrier_dismissible`, `barrier_color` and `barrier_builder`. `DismissIntent` (Escape) pops a route only when its barrier is dismissible. The barrier's tap calls `maybe_pop` on the route's own `PageHandle`, which answers `false` for a route that is not on top or is gone | `crates/flui-widgets/src/navigator/page_route.rs:472`, `:511`, `:524`; `modal_route.rs:534`, `crates/flui-widgets/src/navigator/route_keys.rs:88`; `crates/flui-widgets/src/navigator/page_handle.rs:100` |
| The menus FLUI has, `ContextMenuArea` and `MenuAnchor`, show one popup menu, a `PopupRoute` with a dismissible barrier, pushed through the navigator handle and anchored at a rectangle computed when it opens. Each state closes its menu when it is disposed. A descendant of a scrollable can subscribe to its position | `crates/flui-widgets/src/popup_menu.rs` (`Presenter::present`, `MenuPanelState::dispose`), `context_menu.rs` and `menu_anchor.rs` (`dispose`); `ScrollPositionScope::position_of`, `crates/flui-widgets/src/scroll/scroll_position_scope.rs:63` |
| A semantics node records the render object that formed it. Configurations merged into it keep no identity of their own. A region node (a link in a paragraph) records its host render object instead, readable only inside `flui-semantics`. An unbound node has neither | `crates/flui-rendering/src/pipeline/owner/semantics.rs:942`; `SemanticsNode::source_render_id`, `hosted_region` (`crates/flui-semantics/src/node.rs:209`, `:219`) |
| An accessibility action is resolved and invoked by `PresentationState::dispatch_semantics_action`, which checks for a closing presentation once, at entry, and answers `Ok(())` whatever the handler did. The agent makes that one call, sets its panic answer to "the handler panicked" before it, and reports that answer with the code `platform` and the effect `may_have_run`. A host counts `Ok` as handled and anything else as dropped | `crates/flui-runtime/src/presentation/accessibility.rs:184`; `crates/flui-runtime/src/ui_runtime/agent.rs:1132`, `:281`, `:314`; `crates/flui-runtime/src/ui_runtime/input.rs:989` |
| The agent's action names `Invoke`, `Toggle` and `Select` resolve to `SemanticsAction::Click`, and `ShowContextMenu` to `ShowContextMenu`. `ActionName` has no `Click` | `crates/flui-semantics/src/agent.rs:150`, `:156` |
| `EffectKind` is a closed union of four values; `ErrorCode` is an open one whose reader reads an unknown code as `platform` | `crates/flui-protocol/src/act.rs:61`, `crates/flui-protocol/src/error.rs:66`, `OPEN_UNIONS` in `crates/flui-protocol/tests/wire_schema.rs:295` |
| `flui_testing::a11y::invoke_semantics_action` resolves and invokes by hand from a `PipelineCell`. Its three callers are `Harness`, `LaidOut` and `gesture_alternatives.rs` of `flui-testing`, each of which holds a presentation. Four test files of `flui-widgets` resolve with `PipelineOwner::resolve_semantics_action` and invoke by hand too, in a test target that allows `clippy::disallowed_methods` at its root | `crates/flui-testing/src/a11y.rs:663`, `crates/flui-testing/src/widgets/harness.rs:218`; `crates/flui-widgets/tests/catalog_disclosure.rs`, `catalog_slider.rs`, `scroll.rs`, `semantics.rs`, `tests/main.rs:6` |
| The presentation builds its `GestureBinding` first and its `BuildOwner` after, in two constructors, and passes the focus manager to the owner through `with_focus_manager` | `crates/flui-runtime/src/presentation/assembly.rs:44`, `:157`, `:462` |
| `SemanticsAction` is `#[non_exhaustive]` with 21 variants and an `ALL` list, both emitted by the `vocabulary!` macro | `crates/flui-protocol/src/semantics.rs:367`, `crates/flui-protocol/src/vocabulary.rs` |

Scope: `flui-interaction` (the event, the registry, the contact's record in the binding, the
answer of a down's hit test), `flui-objects` (`RenderTapRegion`, `RenderTapRegionScope`),
`flui-view` (the capability), `flui-runtime` (wiring, the hit closure, the activation door),
`flui-semantics` (the render object of a resolved action), `flui-protocol` (the
class of an action), `flui-sdk`, `flui-testing` and `flui-widgets` (`TapRegion`,
`TapRegionScope`, the popup route's two forms, the field's overlays). Liveness (§3) needs two
read-only predicates of `flui-rendering` that are not public today. A change to that crate
carries its ADR (`AGENTS.md`, "Build what is accepted before designing further"); this record is the
one for them, with the owner's leave of 2026-12-09 ("Open questions"). The pipeline gains no
behaviour.

The question: who decides that a tap is inside or outside a region, from what, for which
origins and in which phases; what a region that consumes an outside tap does to the contact;
what an accessibility activation tells a region; and which of the barrier and the region
closes a popup.

## Decision drivers

- The hit path is driver-owned. A decision that needs the path inside a pointer handler
  changes `flui-rendering`.
- Geometry does not decide. An overlay above a region, a clip around it and a transform over
  it all make a rectangle test wrong.
- An open menu does not freeze what is under it. A scroll, a drag and a hover outside it run,
  and a tap outside closes it. Flutter's `RawMenuAnchor` and `MenuAnchor` work so, with
  `consumeOutsideTaps` off by default (`raw_menu_anchor.dart:235`, `:854`;
  `menu_anchor.dart:261`), and so does the HTML Standard's light dismiss, which lets every
  event through. A menu bar needs it: the pointer moves from one open menu to its neighbour. A
  modal surface, a dialog or a sheet, is the opposite case and stays behind a barrier.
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
- A pointer and a screen reader that reach the same control tell the regions around it the
  same thing.
- A contact costs the registry work at its down and at its end. Nothing is read per frame, a
  move costs one comparison, and a presentation with no region pays one empty check per down.
- The agent protocol's closed unions stay closed (ADR-0342).
- The defects other trackers record for this behaviour are the checklist ("More information").

## Considered options

Who classifies a contact:

1. The binding owns a registry and records, at the down, which live regions the full hit path
   is inside. A consuming region joins the contact as a hold. Liveness is read from the tree
   the hit test read. A popup route is in one of two forms, a modal barrier or a region. An
   accessibility activation passes one door, which tells the regions by render ancestry and
   stops for none.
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
10. Give a menu's route a dismiss layer that absorbs nothing: a layer under the page that
    joins the hits below it and pops on its own tap.
11. Classify an activation by hit-testing the centre of its node, as Flutter does.
12. Classify no activation: hide what lies outside a consuming region from assistive
    technology while it is open.
13. Let a consuming region stop an activation outside it, and report the stop with a typed
    outcome.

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
    /// The contact or the activation the event belongs to: one value from its `Down` to its
    /// terminal, and never the value of another.
    pub contact: TapContactId,
    /// The buttons pressed at the `Down`, the same set in every phase.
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
- **A terminal names its down.** `TapContactId` comes from the registry's `IdMint`, one per
  record (§3) and one per activation (§6). Two contacts outside a region, or an activation
  that arrives while a contact is down, end with their own ids, so a region that keeps a
  pressed state per contact clears the right one. A down whose id cannot be minted builds no
  record and reaches no region.
- `Tap` follows an `Up` of a contact that never travelled past the hit slop of its pointer
  kind (`GestureSettings::exceeds_hit_slop(kind, delta)`) and that no other member held on
  its down (§4). The slop is latched by the first sample that exceeds it, so a contact that
  leaves and returns is not a tap. The latch reads every `Move` the binding admits for the
  contact, before the move is coalesced or resampled, and the position of the `Up`. A `Tap`
  has no bound on its duration: a long press that stays in place ends in a `Tap`.
- `Tap` does not depend on the arena's verdict: a region learns of a tap whoever won the
  contact. A drag reports `Down` and `Up` and no `Tap`.
- Every button is reported. `buttons` is latched on the record at the `Down`, so the `Up`,
  the `Cancel` and the `Tap` of a secondary press say secondary although no button is down
  when they are told. An activation reports the button its action stands for: primary for
  `Click`, secondary for `ShowContextMenu`.
- A region hears the `Up` and the `Tap` after the motion the route is still owed, and before
  the route's dispatch of the up and the arena's sweep. A field that commits on losing focus
  has committed when the button under the tap runs.
- A region hears the `Down` after the route's targets have heard it, and before the arena
  closes for the contact. A contact that a region's callback ends then has targets that
  heard a down to cancel (§3).
- A region chooses the phase it acts on. The two this record builds act on `Tap`: a field
  drops focus, and a popup route pops (§5). So a drag that starts outside closes nothing, a
  press outside closes at its release whatever its length, and both origins end the same way
  (§6).
- A wheel, a pan-zoom session and a touchpad swipe open no contact and reach no region. A
  host action without a contact gets its own `TapOrigin` variant when a host first produces
  one; none is delivered as a pointer at an invented position.

### §2. One registry, owned by the binding

```rust
// flui-interaction
/// What the registry asks of a registered region. The cell of `TapRegion`'s state is the one
/// implementation.
pub trait TapRegionCell {
    /// The region's group now.
    fn group(&self) -> TapRegionGroup;
    /// Whether a contact whose down is outside the region is held (§4).
    fn consumes_outside(&self) -> bool;
    /// The region's render object, `None` while it is detached.
    fn render_id(&self) -> Option<RenderId>;
    /// Whether the window shows the region and none of `scopes` hides it (§3). `false` while
    /// its render object is detached, and when the tree cannot be read.
    fn is_live(&self, scopes: &[RenderId]) -> bool;
    /// Tells the region of `event`, which was on `side` of it.
    fn deliver(&self, event: &TapRegionEvent, side: TapSide);
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapSide { Inside, Outside }

impl TapRegionRegistry {
    pub fn register(
        &self,
        cell: Weak<dyn TapRegionCell>,
    ) -> Result<TapRegionRegistration, IdExhausted>;
    pub fn mint_group(&self) -> Result<TapRegionGroup, IdExhausted>;
    /// Tells the live regions the three phases of an activation (§6) and answers the first
    /// panic of their callbacks. `scopes` are the scopes above the activated render object,
    /// and `is_inside` answers whether a region's render object is above or below it.
    pub fn tell_activation(
        &self,
        buttons: PointerButtons,
        scopes: &[RenderId],
        is_inside: &dyn Fn(RenderId) -> bool,
    ) -> FirstPanic;
}
```

- `TapRegionRegistry` *(proposed, `flui-interaction`)* is created by the `GestureBinding` in
  its constructor and owned by it (`GestureBinding::tap_regions()`). The presentation's
  assembly passes the same `Rc` to the `BuildOwner` through the constructor that takes the
  focus manager, which gains the parameter, in both constructors of `PresentationState`
  (`assembly.rs:157`, `:462`). The signatures carry the hand-off: an owner of a presentation
  cannot be built without the registry of its binding. A detached `BuildOwner::new()` makes a
  registry of its own, as it makes a focus manager, bound to no binding; regions under it
  register and hear nothing. `LifecycleContext::tap_regions()` *(proposed, `flui-view`)* is
  infallible like `focus_manager()`.
- **A region is its registration, and its cell is the one owner of what it says.**
  `TapRegion`'s state registers once, in `create_state`, and holds the
  `TapRegionRegistration` for its life: its `id()` is the region's `TapRegionId`, and its
  `Drop` removes the entry. An entry is that id and the `Weak`. The registry stores no group,
  no callback and no flag, so it holds no copy that a rebuild could leave behind: the state
  writes its cell from its view at each build, and the registry reads the group and the
  consume flag from the cell when a record is built and calls `deliver` when an event is
  told. A view rebuilt with another group, callback or flag is the same region, and the next
  read finds the new value.
- **A group belongs to the state that minted it.** A state that joins several surfaces (an
  opener and its menu, a field and its overlays) mints one in `create_state` and holds it for
  its life. A region whose view names no group gets one its own state mints.
- `TapRegionGroup::maybe_of(ctx)` *(proposed)* answers the group of the nearest region above.
  It is an inherited value: a reader depends on it and is rebuilt when that region's group
  changes. A surface already opened with a group, a pushed route, keeps the group it was
  opened with until it closes.
- **The render object publishes its own id.** The cell holds a `SubtreeAnchor`
  (`flui-objects`) that the state hands to the `RenderTapRegion` it builds. The render object
  writes its `RenderId` there on attach and clears it on detach, so `is_live` reads the object
  that is in the tree now: a region moved by a `GlobalKey` or built again reads the new id,
  and a detached one reads none and is not live. Membership (§3) reads the other identity,
  the `TapRegionId` in the render object's metadata, which the same state gave it.
- `is_live` is the one read of the render tree the binding asks of a region.
  `flui-interaction` sits below `flui-rendering` and names only `RenderId`, which is
  `flui-foundation`'s; the cell, in `flui-widgets`, asks the `PipelineCell` its state took in
  `create_state` (§3). `render_id` is what the door of §6 walks from.
- The registry is borrowed to copy identities out and never across a call into a cell. A
  callback that registers or removes a region finds the registry free. `deliver` runs through
  `flui_foundation::panic::commit`; every member of a delivery is told, newest registration
  first, and the first panic resumes when the binding's own work for the event is done
  (`FirstPanic`). A surface opened from another registered later and hears before it.
- `RenderTapRegion` *(proposed, `flui-objects`)* is a proxy box whose `metadata()` is a
  `TapRegionMember` carrying its `TapRegionId`, and which joins the hits below it
  (`joins_hits_below`). It is on the path wherever the point is inside its box, whether or not
  its child takes the hit.
- `RenderTapRegionScope` *(proposed, `flui-objects`; view `TapRegionScope`, `flui-widgets`)*
  is a proxy box whose `metadata()` marks a scope. A down whose path passes a scope does not
  reach the regions the last paint drew under that scope (§3). It is how a modal surface
  keeps a press on it from the regions beneath it (§5). It gives its subtree no registry of
  its own: a region inside a scope still hears a tap outside the scope.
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
        /// A hit-test hook panicked, so a subtree is missing from `path`.
        cut: bool,
    },
}
```

The record is a `TapContact` *(proposed, private to `flui-interaction`)*, held by the
binding's `CachedPointerRoute` through an `Rc`, as the route holds its `capture`. It holds the
contact's `TapContactId` and latched buttons (§1), the members that hear the contact, each
with its side, whether the contact is held for a consuming member, the slop latch of §1, the
hold latch of §4, and one state: open with the count of members that have heard the `Down`,
or ended with the terminal that is still owed.

- **Membership comes from the answer of the hit test.** The marks are read inside the one
  closure that runs a down's hit test (`binding/mod.rs:1670`), so every later step,
  `keep_only` for a first click included, sees the path after the record is built. A region is
  on the path when its `TapRegionMember` is in `path` or in `enclosing`; a group is inside
  when one of its members is on the path.
- **An embedded surface is inside what surrounds it.** Its hit test starts at its root, so
  the runtime's closure reads `metadata()` up the render ancestors of that root and answers
  them as `enclosing`. A press on a view embedded in a menu is inside the menu, for a pointer
  as for the activation door of §6, which walks the same ancestors.
- **A position that was not tested is outside nothing.** An unanswered down builds no record:
  the route is admitted as it is today and no region hears the contact. A cut path builds a
  record of the members it does hold, each inside; no member is answered outside and no hold
  is taken, since the missing subtree may hold the region the press was in. The same holds
  when the registry is empty: no record, nothing allocated.
- **Liveness is read from the tree the hit test read, per member, when the record is built.**
  A member is live when the window shows its render object and no scope on the down's path
  hides it. The record is built in the closure that ran the hit test, so nothing runs between
  the hit test and these reads.
  - *Shown* is the hit test's own gate, `PipelineOwner::shows(id)` *(proposed: `is_shown_box`
    of `crates/flui-rendering/src/pipeline/owner/hit_test.rs`, made public)*: placed by the
    last layout of every ancestor, drawn by the last paint of every ancestor, under no
    follower the last composite hid.
  - *A scope hides* a render object that is outside the scope's subtree and whose branch, at
    their nearest common ancestor, the last paint drew before the scope's:
    `PipelineOwner::painted_before(a, b)` *(proposed)*, read from the child orders the last
    paint recorded, and `false` when one of the two is an ancestor of the other. So a scope
    never hides its own ancestors: a region above the navigator hears a tap on every route,
    as Flutter's does (`ModalRoute.isCurrentOf(context) ?? true`, `tap_region.dart:576`).
    What is inside the scope, or drawn over it, stays live: a menu open over a dialog still
    closes on a tap in the dialog.
  - Neither read looks at `needs_layout`, so a region marked for layout by an earlier event
    of the same batch is still live, and neither reads a navigator, so a route pushed and not
    yet built covers nothing. No public read of `flui-rendering` serves instead:
    `presented_placement` and `presented_nodes` answer no for a node awaiting layout,
    `hit_test_from` reaches the gate only as a probe at a point, and nothing public orders
    two branches.
  - A member that is not live is not listed: it hears nothing, and its consume flag holds
    nothing. `TickerMode` is not read: it mutes animations, and a region under a paused
    ticker can be on screen.
- **The record lists members, not groups.** A member's group and consume flag are read once,
  when the record is built. Every later event of the contact goes to the listed members with
  the side they were listed with, so a region whose group changes while the contact is down
  keeps the answer of the down and still hears its one terminal. A region that mounts, or
  whose group becomes a listed one, after the down hears nothing of that contact. A listed
  member whose state is gone has nobody to tell and is skipped. No second hit test runs, so a
  region that moved between the down and the up cannot flip the answer.
- **A down the binding refuses reaches no region.** A first click that no first-click box
  holds only brought its window forward: the binding refuses it before it takes a sequence or
  a target, and no region hears it. The same holds for a down refused because sequence
  identities are exhausted or the pointer cap has no room: its record is dropped with no
  member told, and a record no member has heard owes nothing. A first click a box does hold
  is a contact like any other, classified from the whole path.
- **The order of a down's arm.** After the hit test and the refusals:
  1. `admit` commits the route with its record. A route the pointer already had is ended
     first (the table below).
  2. The binding joins the contact as a hold when a live consuming member is outside (§4).
  3. The route's dispatch of the down, as today.
  4. The hold latch of §4, which reads the arena and runs no callback.
  5. The listed members hear `Down`, each only while the record is open.
  6. The arm reads the record. If the contact ended in step 3 or step 5, the arm stops and
     closes no arena: whatever ended the contact ran its terminal for the targets and the
     arena, and a second down on the pointer ran its own arm, close included, for its own
     contact. So no step of this arm names the pointer of a contact that is no longer its
     own.
  7. Otherwise the arena's close for the pointer.
- **An end while the `Down` is told.** The members are told one at a time, and a callback can
  end the contact: a second down on the pointer, a lost capture, an eviction. The route's
  targets have heard the down (step 3) and hear its cancel from the terminal, as for any
  contact. For the regions the end is committed on the record at once, and its `Cancel` is
  not told from inside the callback. When the running callback returns, the delivery finds
  the record ended, tells no further member the `Down`, and tells `Cancel` to the members
  that heard it, in the order they heard it. No member hears its `Cancel` inside its own
  `Down`, and a member that had not heard the `Down` hears nothing of the contact.
- **A removed route is reached through its end.** `PointerSequences` removes a route in
  `detach`, in `drain`, and in `admit` when the pointer already had one. Each answers what it
  removed as a `Removed` *(private)*, and the route inside is reached only through
  `Removed::end(self, end)`, which commits the end on the record before any callback and
  answers the route with what the caller owes the regions: the terminal, or nothing when a
  delivery of the `Down` is in flight and owes it. The first end wins: the record is shared,
  and a second end finds it ended and owes nothing. `end` is the first thing a caller does
  with what it removed, so no callback runs between a removal and the commit of its end.
  - What the types hold: no caller acts on a removed route without naming how the contact
    ended, because the route is private to `Removed`.
  - What they do not hold: a `Removed`, or the terminal `end` answers, that a caller binds
    and drops. `detach` answers an `Option` and `drain` a `Vec`, which `unused_must_use` does
    not look into, so the three removers are `#[must_use]` functions themselves, as is `end`;
    a value bound and dropped is found by the table test below, one row per caller, and by
    the reader of a change to those callers.

| What ends the contact | Removed by | The members that heard its `Down` hear |
|---|---|---|
| An up | `detach`; `finish_terminal_sequence`, from the terminal arm | `Up`, then `Tap` where §1 allows it |
| A cancel from the platform, a release whose position is not finite | `detach`; `finish_terminal_sequence`, from the terminal arm | `Cancel` |
| A second down on the same pointer; eviction at the pointer cap | `detach`; `finish_terminal_sequence`, from `supersede` | `Cancel` |
| A lost capture | `detach`; `finish_terminal_sequence`, from `drain_capture_losses` | `Cancel` |
| A window that lost focus, a removed device, a withdrawn surface | `detach`; `finish_terminal_sequence`, entered with a synthesized cancel | `Cancel` |
| A route the pointer already had when this down reached `admit`: a contact that a callback earlier in the arm (a superseded contact's cancellation, a hit-test hook) admitted for the same pointer | `admit`, in the down's arm | `Cancel` |
| A lifecycle pause | `drain`; `clear_all_pointer_state_capturing_panic` | `Cancel` |
| A closing presentation | `drain`; `retire_closed` | `Cancel` |
| A close that preserves a failure, from its start or from its first held panic | `drain`; `retire_closed` | nothing |

- **A region is told wherever an arena member is told.**
  - On a lifecycle pause the route's targets hear nothing and the arena tells its members; a
    region hears `Cancel` there. The rustdoc that calls the pause path silent
    (`cancel_active_pointers`, `binding/mod.rs:1328`) is rewritten with the code: silent for
    the route's targets.
  - In a close, the regions are one step of `retire_closed`, after the arena's drain and in
    the mode that drain ran in (`ClosePanic::preserving()`, read once where the arena's mode
    is read, `binding/mod.rs:1276`). An ordinary close tells `Cancel`. A close that preserves
    a failure tells no arena member and no region, and so does an ordinary close from its
    first held panic on.
  - A close asked for from inside a dispatch tells no region until it retires, as it tells no
    route target (`withholds_delivery()`). A terminal that is in flight then, an up whose
    owed motion closed the presentation, tells neither `Up` nor `Tap`: its end is committed,
    its record stays owed, and the binding keeps the record for the retirement's step, which
    tells it `Cancel` or nothing by its mode.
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
- **The flag is off unless a region's view sets it, on every platform.** An outside press
  then reaches what is under it, as under Flutter's `MenuAnchor`
  (`raw_menu_anchor.dart:235`). No platform convention sets it: `PlatformConvention` holds no
  such field, and this record adds none. A menu may set it, and `ContextMenuArea` does (§5).

This replaces the sentence of ADR-0208 §2 rule 4 that names the moving scrollable as the one
producer of a hold. The rest of rule 4 stands. A hold is admitted by:

1. a scrollable touched while it moves (`HoldGestureRecognizer`);
2. a double tap, for a bounced second down, so that no tap wins the bounce;
3. the binding, for a contact whose down is outside a live consuming region.

ADR-0208 §3 says that one contact has one hold. It speaks of the holds a composition
(`Sequenced`) nests on one route. The binding's hold is no member of a composition, and a
contact outside a consuming region over a moving scrollable carries it beside the
scrollable's: both are holds, neither claims, and a moving member takes the contact from both.

The row this adds to the ownership table of ADR-0208 §1, held by `assert_ownership_table`:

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

```rust
// flui-widgets
/// How a tap outside a popup route with no barrier is taken.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutsideDismissal { /* the group, and whether the tap is consumed */ }

impl OutsideDismissal {
    /// A tap outside `group` pops the route and reaches what is under it.
    pub fn new(group: TapRegionGroup) -> Self;
    /// Whether the press that closes the route is held from the detectors under it (§4).
    pub fn consume(self, consume: bool) -> Self;
}

impl<T> PopupRoute<T> {
    /// The route has no barrier, and a tap outside the group pops it.
    pub fn dismiss_outside(self, outside: OutsideDismissal) -> Self;
}
```

- A down inside any member of a group is inside every member.
- **A popup route is in one of two forms, and builds one way to dismiss it by a pointer.**
  The route holds its pointer dismissal in one private field, an enum of the two forms.
  `barrier_dismissible` writes the first and `dismiss_outside` the second, and the later call
  wins, so no route is built with a barrier and a region. `PageHandle::push_popup` takes the
  `PopupRoute<T>` it takes today (ADR-0330 §3).
  - *Modal*, the form a route has today and the one a dialog or a sheet keeps. Its entry is
    the barrier and the page inside a `TapRegionScope`. The barrier absorbs every pointer
    under the page, and a tap on it pops the route when it is dismissible. A down anywhere on
    the entry passes the scope, so no region beneath the route hears it, in this navigator or
    in one that encloses it, and a consuming region under a dialog holds nothing in the
    dialog. A surface drawn over the dialog, a menu opened from it, is not beneath it and
    still hears. A region above the navigator is an ancestor of the scope and still hears.
  - *Dismissed outside*, for a menu or a popover. Its entry is the page in a `TapRegion` of
    the group, with no barrier, no absorber and no scope; `barrier_color` and
    `barrier_builder` are read in the modal form only. An outside `Tap` calls `maybe_pop` on
    the route's own `PageHandle`, the call the barrier's tap makes today, which refuses a
    route that is not on top or has popped. The region consumes when the route's
    `OutsideDismissal` says so. What is under the route scrolls and hovers as it does with no
    route, and, where the route does not consume, takes a tap and a secondary click too.
- **The keys and the assistive side of a route are the same in both forms.**
  - Escape. A route is dismissible when its pointer dismissal can pop it: a dismissible
    barrier, or the outside form. `DismissIntent` pops a dismissible route in either form
    (ADR-0079; `RouteKeys::dismissible` reads the one field).
  - A route in either form is modal to assistive technology as it is today: the entries
    beneath are hidden (ADR-0226) and the focus scope keeps keys.
  - The dismiss node. Where the platform convention publishes one (ADR-0020 §6), the modal
    form's is the barrier's, as today. The outside form's is a box that fills the entry under
    the page, takes no hit, and publishes the same button with the same label and reading
    order. It is outside the route's region, so its click is an activation outside (§6): the
    region hears the `Tap` and pops the route, and the node's own handler then calls the same
    `maybe_pop`, which refuses a route that has popped. The route pops once.
  - ADR-0020 §6 stands for the modal form, and ADR-0330 §2's "the barrier, the focus scope,
    the back and dismiss keys and the typed result are the route's" stands with the pointer
    dismissal, a barrier or a region, in the barrier's place.
- **`ContextMenuArea` moves to the second form** in the change that builds it, with the group
  its state reads from above or mints. It keeps pushing through the navigator handle and
  closing by `RouteId`, which `AGENTS.md` leaves to the menus' popup placement.
  - A press on the opener of an open menu is inside the menu (the opener's region and the
    menu share the group), and a menu opened from a field is inside the field.
  - It consumes, on every platform. The barrier it leaves swallowed the press that closed
    the menu on every host, and the move keeps that. The swallow is now the hold's: no
    detector under the press acts, so a secondary press outside closes the menu and opens no
    other, as today. A scroll or a drag that starts there runs, and a raw `Listener` hears
    the contact (Consequences).
  - It closes its menu when the nearest scrollable above the area scrolls
    (`ScrollPositionScope`). The menu's anchor is a rectangle fixed when it opened, and the
    content it belongs to can now move away under it. Flutter's `RawMenuAnchor` closes on an
    ancestor's scroll for the same reason (`raw_menu_anchor.dart:568`).
- A field's own overlays are inside it. The selection handles and the selection toolbar are
  overlay entries outside the field's render subtree. The field's state holds the field's
  group (§2), and each overlay entry it owns that takes a hit reads the group from that state
  when it builds and wraps its content in a `TapRegion` of it. Liveness is per member, so a
  field a page covers hears nothing even while one of its overlays is still shown.
- **A region has one group, and groups do not nest.** A surface opened from inside a region
  joins its opener's group and no group around it. A field inside a popover that is dismissed
  outside is the case: a tap on the field's toolbar is inside the field and outside the
  popover, and closes the popover. This record builds no such popover and leaves the rule
  open ("Open questions").

### §6. An accessibility activation passes one door

```rust
// flui-protocol, beside the enum, so the match needs no wildcard
impl SemanticsAction {
    /// Whether the action is what a tap or a long press on its node does.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn is_activation(self) -> bool { /* one arm per variant */ }
}
```

- **An activation is `Click` or `ShowContextMenu`.** They are what a tap and a long press do,
  the two actions Flutter's regions hear (`tap_region.dart:241`). `is_activation` is `false`
  for every other action: `Focus`, `Blur`, the value and selection actions, `Expand`,
  `Collapse`, `Increment`, `Decrement`, `CustomAction`, the scroll actions and the tooltip
  actions. Such an action tells no region. A focus request aimed at one field closes no
  popover over another. A variant added to the vocabulary does not compile until it has an
  arm.
- **Regions hear an activation, and none stops it.** The handler runs after the regions were
  told, whatever their consume flags say: a flag is a hold in a pointer's arena, and an
  activation has no arena. Nothing this record builds could stop one anyway. A route in
  either form hides what is beneath it from assistive technology (§5), and a field does not
  consume.
- **The door is `PresentationState::dispatch_semantics_action`, and its order is written
  there once.** It checks that the presentation is not closing, resolves the request, tells
  the regions when the action is an activation, checks again that the presentation is not
  closing, and invokes the handler. A region's callback that closes the presentation
  therefore runs no handler: the invocation is dropped and the door answers
  `PresentationClosed`. `SemanticsActionInvocation::invoke` joins `disallowed-methods` in
  `clippy.toml`, and that one call carries the one `#[expect]` with its reason. The hosts and
  the development agent reach the door today; the testing kit reaches it too (§7), so no
  caller sequences the steps itself.
- **Classification is by render ancestry, in both directions.** The resolved invocation
  carries the render object of its node: the one that formed a boundary node, or the host of
  a region node. A group is inside when a member's `RenderTapRegion` is an ancestor of that
  render object, or has it as an ancestor (a region below a node its descendants merged
  into). The door walks up from the target, reading the same `metadata()` a hit path carries,
  the scopes among it, and walks up from each region's `render_id` (§2) for the other
  direction; `TapRegionRegistry::tell_activation` takes both answers. Liveness is the rule
  of §3 with those scopes. No pointer is synthesised and no rectangle is consulted. An
  unbound node has no render object and is not classified.
- **A region hears the three phases of a tap.** `Down`, `Up` and `Tap`, in that order, with
  origin `TapOrigin::Semantics`, one `TapContactId` and the button of §1, each to every live
  member before the next. A region that acts on `Down` and one that acts on `Tap` both act,
  as they do for a pointer.
- **Order, and a panic.** Every region is told, then the handler is invoked, and the first
  panic of either resumes afterwards. A region callback that panics changes neither who is
  told nor whether the handler runs.
- **What each caller reports.**
  - A host has no reply channel. `apply_accessibility` answers handled for an `Ok`, as today.
  - The development agent makes its one call, as today, and an `Ok` of the act call still
    means the action reached the element's handler. Its answer for a panic is the one it sets
    before the call, the code `platform` with the effect `may_have_run`: a region's callback
    and the element's handler are both application code run for the action, and after a
    region's panic the handler still ran. The rustdoc of `AgentError::HandlerPanicked` names
    both. The protocol gains no value.
- **A keyboard activation is not classified.** It has no position. Keeping keys inside a
  popup is the focus scope of its route.

### §7. The doors a test uses

A pointer case runs through `flui_testing::scenario::Tester`. An activation case runs through
`Tester::try_semantics_action` (`crates/flui-testing/src/scenario/tester.rs:751`), which
reaches `PresentationState::dispatch_semantics_action` through the window's agent. The agent's
names `Invoke`, `Toggle` and `Select` resolve to `SemanticsAction::Click` and its
`ShowContextMenu` to `ShowContextMenu` (`crates/flui-semantics/src/agent.rs:150`); every other
name resolves to an action that is no activation and reaches no region.

`flui_testing::a11y::invoke_semantics_action` stops resolving and invoking by hand. It decodes
the request and hands it to the door of the presentation its caller holds, through
`UiRuntime::dispatch_semantics_action_for_test` *(`flui-runtime`, behind
`cfg(any(test, feature = "testing"))` as `presentation_closing_for_test` is)*, which answers
the door's own `Result`. So a `Harness` or `LaidOut` case passes the door production passes,
its two closing checks included. No case about a region's behaviour lands on `Harness` or
`LaidOut`, which move with the migration of ADR-0400; the one new case there is the kit's own
test that its door is the runtime's, `the_kit_door_tells_regions_as_the_runtime_door_does`.

Four test files of `flui-widgets` resolve with `PipelineOwner::resolve_semantics_action` and
invoke by hand. They move to `Tester::semantics_action` in the change that builds §6. Their
target allows `clippy::disallowed_methods` at its root for another reason, so the lint does
not see them; the check of that change is a search for a resolved invocation invoked in any
`tests/` directory, which leaves only `flui-semantics`, the crate that owns the invocation. A
site that cannot move in that change gets its entry in `docs/gaps.md` there.

### Consequences

- Good, because the inside-or-outside answer of a contact is one value per member, written
  once from the path the driver produced, and no geometry enters it.
- Good, because an open menu changes what a tap under it does and nothing else: a scroll, a
  drag, a hover and a raw `Listener` behave as they do without the menu.
- Good, because liveness and the hit test read one tree at one instant, and neither reads the
  navigator.
- Good, because a route holds one pointer dismissal, and a dialog keeps what is under it out
  of reach.
- Good, because the rule "a contact held on its down is no tap" has one owner, the arena, for
  detectors and for regions.
- Good, because the activation route adds one step to a door that exists, and no outcome,
  error code or protocol value.
- Bad, because a widget that acts on a raw `Listener`'s `Up` is not stopped by a consuming
  region. Such a widget is a detector written by hand; `GestureDetector` is the form a
  consuming region stops. `ContextMenuArea`'s barrier stopped both, so a selection in a field
  under an open context menu now moves on the press that closes the menu.
- Bad, because `ContextMenuArea` changes behaviour: what is under an open context menu now
  scrolls and hovers, the menu closes when its ancestor scrolls, and its tests of the barrier
  move to the region.
- Bad, because a consuming region does not stop an activation. An application's own consuming
  region on a surface that is not a route lets a screen reader's click through where it
  holds a pointer's tap ("Revisit when").
- Bad, because a route popup stays modal to assistive technology while a pointer reaches
  what is under a menu. That is how the platforms' own menus read to a screen reader.
- Bad, because the binding's down path gains work when a region is mounted: one pass over the
  path, and for each registered region one walk to the root and one paint-order read per
  scope on the path. The cost grows with the number of mounted regions.
- Bad, because liveness needs two public predicates in `flui-rendering`, and the closure of
  `dispatch_pointer_on` changes its return type, which every host's call follows.
- Bad, because groups do not nest (§5).
- Neutral, because a region reacts on `Tap` or on `Down` by its own choice, and both origins
  deliver both.

### Confirmation

The compiler and clippy:

- A removed route is private to `Removed` and reached only through `Removed::end`; the three
  removers and `end` are `#[must_use]`.
- `SemanticsAction::is_activation` has one arm per variant under
  `#[deny(clippy::wildcard_enum_match_arm)]`.
- `SemanticsActionInvocation::invoke` is a disallowed method outside
  `PresentationState::dispatch_semantics_action`, the door every caller passes.
- The registry's entry type has no field for a group, a callback or a flag.
- A popup route holds its pointer dismissal in one field of an enum type.
- The constructor of a presentation's `BuildOwner` takes the registry.
- `TapRegionCell` names no type of `flui-rendering`: `flui-interaction` does not depend on it.

Tests, by name. Each row is a failure a design of this behaviour allows:

| Failure | Ruled out by |
|---|---|
| An action without a class, or a class wider than a tap | `is_activation`'s match; `every_semantics_action_has_a_tap_class` pins the two lists over `SemanticsAction::ALL`; `an_action_that_is_no_activation_reaches_no_region_and_runs` (rows: `Focus`, `SetValue`, `Expand`, `ScrollIntoView`) |
| An activation a region stops, or one decided by a panic | `an_activation_outside_a_consuming_region_still_runs_its_action`, `a_panicking_region_callback_still_runs_the_handler` |
| A region that acts on the down never closing on an activation | `a_region_that_acts_on_down_closes_on_an_activation` |
| A presentation closed by a region's callback still running the handler | `a_presentation_closed_by_a_region_callback_runs_no_handler` |
| Tests on a door applications do not have | §7; `the_kit_door_tells_regions_as_the_runtime_door_does` (rows: a region is told, a region's callback that closes the presentation runs no handler) |
| A region live when it is not on screen, or dead when it is | `a_region_on_a_covered_page_hears_no_outside_tap`, `a_region_on_a_branch_that_is_not_shown_hears_no_outside_tap`, `a_region_under_an_offstage_parent_hears_no_outside_tap`, `a_region_marked_for_layout_at_the_down_still_hears`, `a_down_before_a_pushed_route_is_built_is_classified_by_the_frame_on_screen`, `a_covered_field_hears_nothing_through_its_overlays`, `a_region_attached_again_is_live_again` (rows: moved by a `GlobalKey`, its render object replaced) |
| A region under a modal surface hearing, or holding, a press inside it; a region above every route hearing none | `a_tap_in_a_dialog_reaches_no_region_beneath_it` (rows: the same navigator, a dialog of an enclosing navigator, a consuming region beneath), `a_menu_over_a_dialog_closes_on_a_tap_in_the_dialog`, `a_region_above_the_navigator_hears_a_tap_on_every_route` (rows: a page, a dialog, a menu) |
| Two ways to dismiss one popup, or a menu that freezes what is under it | `a_popup_route_keeps_the_dismissal_set_last`; `an_open_menu_absorbs_no_pointer_beneath_it` (a route that does not consume: a scroll, a hover, a secondary click), `a_press_outside_a_menu_closes_it_at_release_whatever_its_length`, `a_field_under_its_own_popup_still_hears_a_tap_outside_both`, `a_tap_outside_two_stacked_menus_closes_both` |
| A route with no barrier that a key or a screen reader cannot dismiss, or that pops twice | `escape_closes_a_route_dismissed_outside`, `the_dismiss_node_of_a_route_dismissed_outside_pops_it_once` |
| A context menu that lets its closing press through, or stays open over content that scrolled away | `a_context_menu_swallows_the_press_that_closes_it`, `a_context_menu_closes_when_an_ancestor_scrolls` |
| An opener or a field outside its own popup or overlay | `a_tap_inside_a_popup_is_inside_its_opener`, `a_press_on_the_opener_of_an_open_menu_is_inside_the_menu` (rows: a region above the opener, none), `pressing_a_selection_handle_is_inside_the_fields_region`, `tapping_the_selection_toolbar_is_inside_the_fields_region` |
| Membership read from a pruned, an empty or a cut path | `a_first_click_inside_a_region_is_inside_it`, `a_click_that_only_activates_its_window_reaches_no_region`, `a_down_refused_for_identities_or_the_cap_reaches_no_region`, `a_down_the_tree_could_not_answer_reaches_no_region`, `a_down_whose_hit_test_panicked_is_outside_no_region`, `a_press_on_an_embedded_view_is_inside_the_region_around_it` (a pointer and an activation) |
| A contact that ends unheard or twice | `Removed::end`; `a_contact_that_ends_without_an_up_reports_cancel_once` (one row per row of §3's table), `an_up_is_classified_against_the_path_of_its_down`, `a_claimed_hand_off_tells_no_region` |
| A down's callback that ends its contact, with the arm going on for the next one | `a_contact_ended_from_a_down_callback_reports_its_terminal_once`, `a_second_down_from_a_region_callback_leaves_the_new_contact_whole`, `a_cancel_caused_by_a_down_callback_arrives_after_that_callback` |
| A close that tells a region where it tells no arena member, or the reverse | `a_close_tells_regions_as_it_tells_arena_members` (rows: ordinary, preserving, asked for during a terminal, turned preserving by a held panic) |
| A terminal a region cannot pair with its down | `two_contacts_outside_a_region_end_with_their_own_ids` (rows: two pointers, an activation during a contact) |
| A region that hears part of a contact | `a_region_mounted_during_a_contact_hears_nothing_of_it` (rows: its own group, a group the record lists), `a_region_whose_group_changes_during_a_contact_keeps_its_answer` |
| A rebuilt region acting on what it was first built with | the entry type; `a_rebuilt_region_uses_its_new_callback_and_consume_flag` |
| A down that stops a fling reported as a tap | `a_contact_held_on_its_down_reports_down_and_up_but_no_tap` (rows: a scrollable touched while it moves, a double tap's bounced down) |
| A region told out of order with the route | `a_region_hears_its_events_in_order_with_the_route` (rows: the down after a `Listener` under it, the tap before the detector under it) |

The rest of the decision:

- Classification: `a_tap_on_an_overlay_above_a_region_is_outside_it`,
  `a_tap_on_an_empty_part_of_a_region_is_inside_it`,
  `a_tap_on_a_second_field_is_outside_the_first`,
  `a_tap_inside_a_group_member_is_inside_every_member`.
- Phases: `a_drag_that_starts_outside_reports_down_and_up_but_no_tap`,
  `a_contact_that_leaves_its_slop_and_returns_is_no_tap` (touch, mouse, and a leave and return
  inside one coalesced batch of moves),
  `a_secondary_button_outside_is_reported_with_its_button` (in `Down`, `Up` and `Tap`),
  `a_wheel_a_pan_zoom_and_a_swipe_reach_no_region`.
- The hold: `a_consumed_outside_tap_reaches_no_detector` (the region hears its `Tap`, no
  detector acts), `a_drag_that_starts_outside_a_consuming_region_still_scrolls`,
  `a_consumed_outside_tap_cancels_no_listener`, and the row "consuming region, outside
  contact" in `assert_ownership_table`.
- Activations: `a_screen_reader_activation_is_classified_by_ancestry`,
  `an_activation_of_a_merged_node_above_a_region_is_inside_it`,
  `a_screen_reader_activation_is_classified_once`.
- Containment: `a_panicking_outside_callback_leaves_the_registry_usable`.
- Cost. A test a pull request runs, `a_move_allocates_nothing_for_the_regions_of_its_contact`,
  compares the heap counts of the moves of one contact with a region mounted and with none
  (`CountingAllocator`). The cost of a down is held by scenarios of
  `flui_testing::perf::Baselines`: a down and an up with no region, with one, and with a
  thousand. Those files are written by the change that builds the registry and compared only
  when `perf.yml` runs, which is on request, so they hold later changes and not that one.
- `harness_tap_region_marks_its_hit_entry_and_joins_the_hits_below` and
  `harness_tap_region_scope_marks_its_hit_entry` are the render objects' harness rows.

An outside tap from touch, mouse and stylus on each host, a first click on an inactive macOS
window, and a screen reader's click outside a focused field (VoiceOver, TalkBack, Narrator)
are runs owed on devices: rows of `crates/flui-native/platform-parity.toml`.

## Pros and cons of the options

### 1. A registry in the binding, a record per contact, a hold, one door

- Good, because the binding is where the hit path of a down already is, unpruned, and where
  every end of a contact already passes.
- Good, because `Targets::metadata` and `joins_hits_below` exist, and a hit entry
  carries its render id.
- Good, because the consuming region reuses an accepted arena rule (ADR-0208 §2 rule 4) and
  the default win's "claims nothing" (rule 5), with no new arena concept.
- Good, because one registry per presentation needs no ancestor lookup and no wrapper around
  the application, and a test mounts a region with no scaffolding.
- Bad, because the binding's down and each remover of a route gain a step, and the hit
  closure's return type changes.
- Bad, because liveness needs two predicates `flui-rendering` does not publish.

### 2. A surface render object that caches hit results

- Good, because the whole feature is two render objects and no binding change.
- Good, because a subtree can scope its own regions with a nested surface.
- Bad, because it needs the hit path inside a pointer handler, which the protocol does not
  carry: a change to the behaviour of `flui-rendering`.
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

### 8. An absorbing barrier for every popup route, regions for the rest

- Good, because nothing in the navigator changes, and Flutter's `showMenu` and
  `DropdownButton` still work so: `_PopupMenuRoute` is a `PopupRoute` whose barrier is
  dismissible (`popup_menu.dart:929`, `:1004`).
- Good, because a route popup needs no group: the barrier takes the press on the opener.
- Bad, because an absorbing barrier takes everything under a menu. Nothing scrolls, and no
  neighbour menu opens on hover. Flutter moved its menus off the route for this:
  `RawMenuAnchor` is an overlay with a `TapRegion` (`raw_menu_anchor.dart:854`).
- Bad, because an absorbing barrier always consumes. A menu that lets the closing click
  through cannot be built on it.
- Bad, because a menu would dismiss by a barrier when it is a route and by a region when it
  is an overlay entry, two behaviours for one widget family.

### 9. A region and no barrier for every popup route

- Good, because a route has one form.
- Bad, because a dialog is modal: nothing under it may scroll, hover or take a drag, and a
  consuming region stops detectors only.
- Bad, because every dialog would need a group and a consume flag to rebuild what the barrier
  gives it.

### 10. A dismiss layer that absorbs nothing

- Good, because it meets the scroll and hover drivers with no change to the binding for a
  route: the layer joins the hits below it, as the HTML Standard's light dismiss keeps no
  event from what is under a popover.
- Bad, because a layer has no group. A press on the opener of an open menu is a press on the
  layer: the menu closes and the opener opens it again, the defect of option 3.
- Bad, because it cannot consume. A layer that takes no contact holds nothing, and one that
  joins the arena to hold is the region's hold reached another way.
- Bad, because its tap detector competes in the arena with the control under the press, so
  whether the menu closes is the arena's verdict and not the menu's.
- Bad, because it serves no surface that is not a route. A field and an overlay entry need
  the registry either way, and a route would then answer the same question by a second
  mechanism.

### 11. Classify an activation by the centre of its node

- Good, because it reuses the pointer route whole. Flutter does it: it listens for the `tap`
  and `longPress` semantics actions, hit-tests the centre of the node's rectangle and calls
  the down callbacks with a synthetic `PointerDownEvent` (`tap_region.dart:240`, `:241`).
- Bad, because the centre of a node can lie under another surface, outside a clip or off
  screen, and the answer is then about some other object.
- Bad, because a pointer at an invented position is what the status-bar defect was
  (#175606).

### 12. Hide what is outside a consuming region from assistive technology

- Good, because an activation outside is then unreachable and nothing needs classifying. A
  route popup already works so (§5).
- Bad, because a region that does not consume, a field, would hear nothing of an activation
  elsewhere: a screen reader's tap on a button would leave the field focused where a
  pointer's tap drops it.
- Bad, because hiding is a fact of the semantics tree, built per frame from an overlay
  entry's plan. A region is not an entry, so each consuming region would add a second
  producer of hidden subtrees to the pipeline.
- Bad, because a consuming overlay entry would trap a screen reader with no dismiss node
  unless every such surface published one.

### 13. A consuming region stops an activation outside it

- Good, because a consuming surface would then act the same for a pointer and a screen
  reader: neither runs the control outside it. Flutter cannot do it: the comment at
  `tap_region.dart:235` records that `consumeOutsideTaps` does not stop a semantics action.
- Bad, because nothing this record builds can produce the stop. A route in either form hides
  what is beneath it from assistive technology, and a field does not consume. The one
  producer would be an application's own consuming region on a surface that is not a route.
- Bad, because the one node an open route leaves outside its region is its own dismiss node
  (§5): a consuming route would stop the click that dismisses it, and report a failure for a
  dismissal that happened.
- Bad, because the stop needs a typed outcome through four crates, a host that answers
  handled for a request it did not run, and an answer for the agent: a new error code, or a
  new `EffectKind`, which is a closed union and a break (ADR-0342 §1).

## More information

Flutter, `flutter/flutter@f452c9e27c91f76dd73ca2dceeee52d647147d54`,
`packages/flutter/lib/src/widgets/tap_region.dart`:

- `:354` handles `PointerDownEvent` and `PointerUpEvent` and nothing else; `:363` classifies an
  up against the result cached for the entry of the down (`:312`).
- `:403` consumes by adding a member to the arena and resolving it accepted.
- `:240` listens for the `tap` and `longPress` semantics actions only, hit-tests the centre of
  the node's rectangle and calls the down callbacks with a synthetic `PointerDownEvent`. The
  comment at `:235` records that `consumeOutsideTaps` cannot stop a semantics action.
- `:576` gates the outside callbacks and the consume flag on `ModalRoute.isCurrentOf`, and a
  region with no route above it stays live.

The same commit, menus: `widgets/raw_menu_anchor.dart:235` (`consumeOutsideTaps = false`),
`:854` (the menu panel in a `TapRegion`), `:568` (an ancestor's scroll closes the menu);
`material/menu_anchor.dart:261`, `:3864`; `material/popup_menu.dart:929`, `:1004` (the route
form, with a dismissible barrier).

Flutter's tracker, read 2026-12-08:

| Thread | What it records | Where this decision answers it |
|---|---|---|
| [#138190](https://github.com/flutter/flutter/issues/138190) | `onTapOutside` fires on the down only, so a drag that starts outside a focused field unfocuses it | §1: the phase; a field acts on `Tap` |
| [#136706](https://github.com/flutter/flutter/issues/136706), [#139555](https://github.com/flutter/flutter/issues/139555) | A region saw only the primary button; a menu opened by a secondary click did not close on a secondary click outside | §1: every button is reported, in every phase |
| [#175606](https://github.com/flutter/flutter/issues/175606), [#177992](https://github.com/flutter/flutter/issues/177992) | The iOS embedder answers a scroll-to-top with a fake touch at the origin; on iPadOS 26.1 a tap near the top edge then arrives twice, and overlays close as they open | §1: a host action without a contact is never a pointer at an invented position |
| [#135327](https://github.com/flutter/flutter/issues/135327) | The click that closes a menu also runs the handler beneath it | §4: the hold |
| [#128317](https://github.com/flutter/flutter/issues/128317) | A region around a dropdown cannot cover its menu, which is a route outside the subtree | §5: the route's group |
| [#112924](https://github.com/flutter/flutter/issues/112924) | A tap on blank space inside a region is not inside it when the child takes no hit | §2: the region is on the path wherever the point is inside its box |
| [PR #155297](https://github.com/flutter/flutter/pull/155297) (the issue it answers, #153093, was not read) | Outside taps reached regions on other routes; the observer form missed shell routes and branch switches | §3: liveness; §5: the scope of a modal route |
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

### Open questions

Each of these needs a design this record does not hold before the section it touches is
built. The owner's leave for the first was granted at acceptance.

1. **Two predicates in `flui-rendering`: granted.** §3 needs `PipelineOwner::shows(id)`, the
   private `is_shown_box` made public, and `PipelineOwner::painted_before(a, b)`, a new read
   of `last_child_paint_orders`. Both only read the records of the last frame. The owner
   granted the pair on 2026-12-09 as an exception for the task that builds §1 to §5, while
   ADR-0304 and ADR-0305 have sections not built. Without them liveness cannot be built: the
   public reads gate on `needs_layout`.
2. **A scope beside what it does not cover.** `painted_before` is true for a region in a
   pane drawn before a nested navigator's pane, although a dialog of that navigator does not
   cover it; with the panes in the other order it is false. Whether a scope hides only what
   an overlapping parent drew under it, and how the hit test would tell such a parent, is not
   decided.
3. **Groups that nest.** A surface opened from inside a region joins its opener's group only
   (§5). A popover that holds a field needs the field's toolbar, handles and menu to be
   inside the popover too. A region for each group above the opener would do it with no
   change to the registry; the shape of that read is not designed.
4. **Consume by button, or by platform.** A contact is held whatever its buttons, so a
   consuming context menu opens no second menu on a secondary press outside it, where the
   desktop platforms' own menus do. A flag per button, or a field of `PlatformConvention`,
   is not decided; no platform's value is fixed here.
5. **The ownership table as one record.** §4 states a row of the table ADR-0208 §1 calls
   normative, ADR-0251 amends that table already, and §4 reads ADR-0208 §3's "one contact has
   one hold" more narrowly than its words. This record supersedes ADR-0208 §2 rule 4 alone, so
   the table stays spread over three records. Whether one record states the whole table and
   supersedes the chain, as the ADR policy asks of a topic with several partial
   supersessions, is open.
6. **Two stacked routes dismissed outside.** Members are told newest registration first
   (§2), so the upper route pops before the lower is told. That the lower is on top by then,
   and pops on the same tap, rests on a pop that leaves the history at once;
   `a_tap_outside_two_stacked_menus_closes_both` settles it when it is built.

Revisit when a host first produces an action without a contact; when the pipeline carries the
hit path to a handler for another reason, which would reopen option 2; when a consuming
surface that is not a route ships in the tree, which would reopen option 13; when a menu
needs assistive technology to reach what is under it, which would reopen the route's
assistive side in §5; or when an application mounts regions by the thousand, which would ask
for a liveness that does not walk from each region.
