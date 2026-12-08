# ADR-0422: A tap is classified against the regions on the path of its down, by the binding

- **Status:** Proposed (2026-12-08)
- **Date:** 2026-12-08
- **Supersedes:** [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) §2 rule 4 only
  (who admits a hold)
- **Related:** [ADR-0208](ADR-0208-gesture-ownership-table-and-composition.md) (the ownership
  table and rule 5, which stand);
  [ADR-0207](ADR-0207-host-input-boundary-and-timeline.md) (a contact and its sequence);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) and
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (state is
  committed before a callback runs, and the first panic is kept);
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (owner-thread state); [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (ids);
  [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (the rung each rule takes);
  [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (popup routes);
  [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (the doors a test uses)
- **Sources:** `flutter/flutter@f452c9e27c91f76dd73ca2dceeee52d647147d54`
  `packages/flutter/lib/src/widgets/tap_region.dart`; `androidx/androidx`, branch `androidx-main`,
  `compose/ui/ui/src/androidMain/kotlin/androidx/compose/ui/window/AndroidPopup.android.kt` (read
  2026-12-08, no commit pinned); the HTML Standard, "Popover light dismiss"
  (<https://html.spec.whatwg.org/multipage/popover.html#popover-light-dismiss>, read 2026-12-08);
  the issue threads under "More information". Each is cited inline. FLUI paths are at commit
  `6a8a479d`.

## Context and problem statement

A text field that drops focus on a tap elsewhere, a menu that closes on a tap outside it, and a
dropdown whose menu counts as part of its button all ask one question: was this tap inside me
or outside me. FLUI has no answer today. A widget that wants one writes a full-window
`Listener` and compares rectangles, which is wrong under an overlay, a clip or a transform.

Flutter answers with `RenderTapRegionSurface`, a render object around the application that
caches the hit-test result of each pointer and compares it with a registry of
`RenderTapRegion`s (`tap_region.dart:204`, `:300`, `:354`). That shape does not fit FLUI: the
hit path is owned by the driver, a `PointerTarget` is data, and a render object's handler does
not see the path (`crates/flui-rendering/ARCHITECTURE.md`, "The hit-test path is driver-owned").
What a render object can do is mark its entry: `RenderBox::metadata()` returns a `HitMetadata`,
and the gesture binding already reads one kind of it on the path (`FirstClickTarget`, read by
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
| A cached route leaves the binding through two exits of `PointerSequences`, `detach` (one contact) and `drain` (all). `detach` serves an up, a cancel of any reason, a second down on the pointer, eviction at the cap and a lost capture, and each reaches `finish_terminal_sequence` with its terminal event. `drain` serves a closing binding and a lifecycle pause, and delivers no event to a route | `crates/flui-interaction/src/binding/pointer_sequences.rs:431`, `:441`; `binding/mod.rs:1888`, `:2375`, `:2573`, `:1262`, `:2757`, `:2617` |
| A first click is hit-tested, then its path is cut to the first-click box and its subtree before the route is resolved; one with no such box is refused before it takes a sequence or reaches a target | `binding/mod.rs:1696` to `:1712` |
| A semantics node records the render object that formed it. Configurations merged into it keep no identity of their own. A region node (a link in a paragraph) records its host render object instead, readable only inside `flui-semantics` | `crates/flui-rendering/src/pipeline/owner/semantics.rs:942`; `SemanticsNode::source_render_id`, `hosted_region` (`crates/flui-semantics/src/node.rs:209`, `:219`) |
| An accessibility action is resolved and invoked by `PresentationState::dispatch_semantics_action`, which answers `Ok(())` whatever the handler did; the development agent then reports `EffectKind::Ran`, and maps an error it does not name to `NodeNotFound` | `crates/flui-runtime/src/presentation/accessibility.rs:184`; `crates/flui-runtime/src/ui_runtime/agent.rs:1143`, `:1145` |
| `SemanticsAction` is `#[non_exhaustive]` with 21 variants and an `ALL` list, both emitted by the `vocabulary!` macro | `crates/flui-protocol/src/semantics.rs:367`, `crates/flui-protocol/src/vocabulary.rs` |

Scope: `flui-interaction` (the event, the registry, the contact's record in the binding),
`flui-objects` (`RenderTapRegion`), `flui-view` (the capability and the activation door),
`flui-runtime` (wiring and the outcome), `flui-semantics` (the render object of a resolved
action), `flui-protocol` (the class of an action and the act schema), `flui-sdk`,
`flui-testing` and `flui-widgets` (`TapRegion`, the popup's group, the field's overlays). None
of them is a crate of the frozen pipeline.

The question: who decides that a tap is inside or outside a region, from what, for which
origins and in which phases, and what a region that consumes an outside tap does to the
contact and to an accessibility activation.

## Decision drivers

- The hit path is driver-owned. A decision that needs the path inside a pointer handler
  changes `flui-rendering`.
- Geometry does not decide. An overlay above a region, a clip around it and a transform over
  it all make a rectangle test wrong.
- One contact has one owner (ADR-0208 §2 rule 7), and a raw `Listener` keeps a contact that
  nobody claimed (rule 5). `EditableText` runs its selection drag in a raw `Listener`.
- State that only the owner thread touches is `Rc` and `RefCell`; a callback runs with the
  borrow released and the state committed (ADR-0287, ADR-0323).
- A rule has one owner at the seam. A widget that has to remember to tell the registry
  something is a rule held by one caller.
- A pointer and a screen reader get one behaviour from one widget.
- A contact costs the registry work at its down and at its end. Nothing is read per frame,
  and a move costs one comparison.
- The defects other trackers record for this behaviour are the checklist ("More information").

## Considered options

1. The binding owns a registry and records, at the down, which live groups the full hit path
   is inside. A consuming region joins the contact as a hold. One function classifies an
   accessibility activation by render ancestry and answers with a typed outcome.
2. A surface render object around the application that caches hit results, as Flutter has.
3. A global pointer listener that tests each region's rectangle, as Compose's popup does.
4. Classify at the down and again at the up, and act only where the two agree, as the HTML
   Standard's popover light dismiss does.
5. Within option 1, consume an outside tap by claiming the contact, as Flutter does.
6. Within option 1, take liveness from the navigator.
7. Within option 1, report a tap from the arena's winner instead of from the contact's travel.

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
  whatever ends the contact (§3).
- `Tap` follows an `Up` of a contact that never travelled past the hit slop of its pointer
  kind (`GestureSettings::exceeds_hit_slop(kind, delta)`) and that no other member held on
  its down (§4). The slop is latched by the first sample that exceeds it, so a contact that
  leaves and returns is not a tap. The latch reads every `Move` the binding admits for the
  contact, before the move is coalesced or resampled, and the position of the `Up`.
- `Tap` does not depend on the arena's verdict: a region learns of a tap whoever won the
  contact. A drag reports `Down` and `Up` and no `Tap`.
- Every button is reported, in `buttons`.
- A region hears each event before the route's targets and the arena act on it: the `Down`
  before the route's dispatch of the down; the `Up` and the `Tap` after the motion the route
  is still owed, and before the route's dispatch of the up and the arena's sweep. A field that
  commits on losing focus has committed when the button under the tap runs.
- A wheel, a pan-zoom session and a touchpad swipe open no contact and reach no region. A
  host action without a contact gets its own `TapOrigin` variant when a host first produces
  one; none is delivered as a pointer at an invented position.

### §2. One registry in the binding's presentation

- `TapRegionRegistry` *(proposed, `flui-interaction`)* is an `Rc` the `BuildOwner` holds, as
  it holds the focus manager, and hands to its `GestureBinding`.
  `LifecycleContext::tap_regions()` *(proposed, `flui-view`)* is infallible like
  `focus_manager()`. Without a gesture binding regions register and hear nothing.
- An entry is an identity and a `Weak` to the cell of the region's state. `TapRegionId` and
  `TapRegionGroup` come from the registry's `IdMint`. Every region is in exactly one group; a
  region given none is the only member of a group minted for it. The registry stores no
  callback, no consume flag and no liveness: each is read from the cell when it is needed, so
  the registry holds no copy that a rebuild could leave behind.
- `TapRegion` *(proposed, `flui-widgets`)* registers in `create_state` and holds a guard whose
  `Drop` removes the entry.
- The registry is borrowed to copy identities out and never across a callback. A callback
  that registers or removes a region finds the registry free: registration answers its guard
  or `IdExhausted`, and the contact in delivery keeps the record of §3. Callbacks run through
  `flui_foundation::panic::commit`; every region of a delivery is told, and the first panic
  resumes when the binding's own work for the event is done (`FirstPanic`).
- `RenderTapRegion` *(proposed, `flui-objects`)* is a proxy box whose `metadata()` is a
  `TapRegionMember` carrying its `TapRegionId`, and which joins the hits below it
  (`joins_hits_below`). It is on the path wherever the point is inside its box, whether or not
  its child takes the hit.
- There is no surface widget and no surface render object.

### §3. A contact's answer is recorded once, at its down

The record is a `TapContact` *(proposed, private to `flui-interaction`)*, a field of the
binding's `CachedPointerRoute`. It holds, for each live group, whether the down is inside it,
and two latches: the slop latch of §1 and the hold latch of §4.

- **Membership comes from the path the hit test returned.** The identities of the
  `TapRegionMember`s on the path are read inside the one closure that runs a down's hit test
  (`binding/mod.rs:1670`), so every later step, `keep_only` for a first click included, sees
  the path after the membership is taken. A group is inside when one of its members is on the
  path.
- **Liveness is one rule, asked per group when the record is built.** A member is live when
  its render object is presented (`PipelineOwner::presented_placement` answers `Some`) and
  its page, where it has one, is current (`PageHandle::is_current`). `flui-interaction` sits
  below `flui-rendering`, so the cell answers, and the registry asks it once per contact. A
  group is live when one member is; every member of a live group hears, a member that is not
  live itself included. A region under its own popup is that case: its page is not current,
  the popup's region in the same group is. No flag is stored and nothing is read per frame.
  `TickerMode` is not read: it mutes animations, and a region under a paused ticker can be on
  screen.
- **Nothing is classified twice.** Every later event of the contact is delivered from the
  record. A region mounted after the down hears nothing of that contact, and one unmounted
  after it is skipped (its `Weak` is dead). No second hit test runs, so a region that moved
  between the down and the up cannot flip the answer.
- **A down the binding refuses reaches no region.** A first click that no first-click box
  holds only brought its window forward: the binding refuses it before it takes a sequence or
  a target, and no region hears it. The same holds for a down refused because sequence
  identities are exhausted or the pointer cap has no room. A first click a box does hold is a
  contact like any other, classified from the whole path.
- **The record ends by value.** `TapContact::end(self, end)` takes the record, so one contact
  cannot end twice. A route leaves `PointerSequences` through `detach` or `drain` and nowhere
  else, and each of the four functions that destroy a route ends its record before it tells
  the route or the arena of the end (`finish_terminal_sequence`, `abandon_detached_sequence`,
  `retire_closed`, `clear_all_pointer_state_capturing_panic`):

| What ends the contact | Route leaves through | The region hears |
|---|---|---|
| An up | `detach`, the terminal arm | `Up`, then `Tap` where §1 allows it |
| A cancel from the platform, a release whose position is not finite | `detach`, the terminal arm | `Cancel` |
| A second down on the same pointer; eviction at the pointer cap | `detach`, `supersede` | `Cancel` |
| A lost capture | `detach`, `drain_capture_losses` | `Cancel` |
| A window that lost focus, a removed device, a withdrawn surface | `detach`, the terminal arm, entered with a synthesized cancel | `Cancel` |
| A lifecycle pause | `drain`, `clear_all_pointer_state_capturing_panic` | `Cancel` |
| A closing presentation | `drain`, `retire_closed` | `Cancel` |
| A close that preserves a failure (`CloseMode::PreservingFailure`) | `drain`, `retire_closed` | nothing, as no arena member is told: that mode omits every optional callback |

  A claimed hand-off (ADR-0208 §2 rule 5) ends no contact. The route's other targets hear
  `Cancel(Claimed)`; a region hears nothing then, and the contact's own end later.

### §4. Consuming an outside tap is a hold, and who admits a hold

For a down outside a live group with a consuming member, the registry joins the contact once,
as a hold (`ArenaMembership::holding_contact`), before the route's dispatch of the down and so
before `arena().close(pointer)`. The consume flags are read when the record is built, before
any callback, so a callback that panics or rebuilds cannot change whether the contact is held.

- The members without a motion role lose or are refused, a tap, a double tap, a long press
  and a `Sequenced` hold among them; a successor fails with its hold
  (`sequenced_successor_fails_with_its_hold`). No detector under the tap acts.
- A member with a motion role competes as its own row of the table says, and takes the contact
  from the hold. Its claim cancels the other `Listener`s of the route, as it does with no
  region present.
- The registry's member claims nothing and has no feeder. Alone, it wins by default and no
  `Listener` is cancelled: a selection drag in a field under an open menu still runs.

This replaces the sentence of ADR-0208 §2 rule 4 that names the moving scrollable as the one
producer of a hold. The rest of rule 4 stands. A hold is admitted by:

1. a scrollable touched while it moves (`HoldGestureRecognizer`);
2. a double tap, for a bounced second down, so that no tap wins the bounce;
3. the tap-region registry, for a contact whose down is outside a live consuming region.

The row this adds to the ownership table of ADR-0208 §1:

| Member \ topology | Orthogonal ancestor scroll | Same-axis ancestor scroll | No competitor |
|---|---|---|---|
| Consuming region, outside contact | holds on the down: members without a motion role lose or are refused; the scroll and any other moving member compete by their own rows, and the winner takes the contact from the hold | same | holds until release; claims nothing, so no `Listener` on the route is cancelled |

**A contact another member holds is no tap, for a detector and for a region.** The arena
answers, to its own crate, whether a member other than a given one holds a contact on its
down. The binding asks once per contact, after the route's dispatch of the down and before the
arena closes for the contact, when every hold has joined, and latches the answer on the
`TapContact`. A latched contact reports `Down` and `Up` and no `Tap`. So a down that stops a
fling is no tap, and neither is a bounce. The registry's own hold is left out by identity: it
stops detectors, and the region still hears the tap it consumed. The scrollable tells the
registry nothing.

### §5. Groups

- A down inside any member of a group is inside every member.
- `PopupRoute` gains `.tap_region_group(group)` *(proposed, `flui-widgets`)*, and the route
  wraps its page in a `TapRegion` of that group, so a menu pushed with
  `PageHandle::push_popup` is inside its opener.
- A region's group is readable below it: `TapRegionGroup::maybe_of(ctx)` *(proposed)*, which
  answers `Some` below any region (§2).
- A field's own overlays are inside it. The selection handles and the selection toolbar are
  overlay entries outside the field's render subtree. The field reads its ambient group in
  `build` and each overlay entry it owns that takes a hit wraps its content in a `TapRegion`
  of that group.

### §6. An accessibility activation passes one door

```rust
// flui-protocol, beside the enum, so the match needs no wildcard
impl SemanticsAction {
    /// Whether the action acts on its target, as a tap does.
    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn acts_on_target(self) -> bool { /* one arm per variant */ }
}

// flui-view
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationOutcome {
    /// The handler ran.
    Invoked,
    /// A consuming region outside the target took the activation; the handler did not run.
    Consumed,
}

pub fn deliver_semantics_action(/* the presentation's owners */, request: SemanticsActionRequest)
    -> Result<ActivationOutcome, SemanticsActionError>;
```

- **Every action has a class.** `acts_on_target` is `true` for `Click`, `ShowContextMenu`,
  `Expand`, `Collapse`, `Increment`, `Decrement`, `SetValue`, `SetNumericValue`,
  `SetTextSelection`, `ReplaceSelectedText`, `Focus` and `CustomAction`, and `false` for
  `Blur`, `ScrollUp`, `ScrollDown`, `ScrollLeft`, `ScrollRight`, `ScrollIntoView`,
  `SetScrollOffset`, `ShowTooltip` and `HideTooltip`. A variant added to the vocabulary does
  not compile until it has an arm.
- **One function delivers.** `deliver_semantics_action` resolves the request, classifies it,
  tells the registry and invokes the handler or does not.
  `PresentationState::dispatch_semantics_action`, which the hosts and the development agent
  reach, calls it and returns its result. `SemanticsActionInvocation::invoke` joins
  `disallowed-methods` in `clippy.toml`; the one call inside the door carries the `#[expect]`
  with its reason.
- **Classification is by render ancestry, in both directions.** The resolved invocation
  carries the render object of its node: the one that formed a boundary node, or the host of
  a region node. A group is inside when a member's `RenderTapRegion` is an ancestor of that
  render object, or has it as an ancestor (a region below a node its descendants merged
  into). Liveness is the rule of §3. No pointer is synthesised and no rectangle is consulted.
- **An action that does not act on its target is not classified.** It tells no region and
  runs.
- **A region hears one event.** `phase` is `Tap`, `origin` is `TapOrigin::Semantics`, and
  `buttons` is empty. There is no contact, so no `Down`, `Up` or `Cancel`.
- **Order, and a panic.** Whether the activation is consumed is decided from the consume
  flags before any callback runs. Then every region is told, then the handler is invoked
  unless the activation is consumed, and the first panic of either resumes afterwards
  (`FirstPanic`). A region callback that panics changes neither who is told nor whether the
  handler runs.
- **A stopped activation says so.** `Consumed` is a value of `Ok`, not a variant of
  `SemanticsActionError`, so no error mapping can turn it into a missing node. The agent
  reports it as `EffectKind::Consumed` *(proposed, `flui-protocol`, `"consumed"`)*, which
  changes the act schema. A host has no reply channel for an action; it traces the outcome.
- **A keyboard activation is not classified.** It has no position. Keeping keys inside a
  popup is the focus scope of its route.

### §7. The doors a test uses

A pointer case runs through `flui_testing::scenario::Tester`. An activation case runs through
the runtime's dispatch and through `Tester::semantics_action`
(`crates/flui-testing/src/scenario/tester.rs:737`), which reaches
`PresentationState::dispatch_semantics_action` through the window's agent. Nothing new lands
on `Harness::invoke_semantics_action` and no test moves onto it;
`flui_testing::a11y::invoke_semantics_action` calls the door for as long as it exists. A
widget test that resolves and invokes by hand is test code, exempt from the lint
(ADR-0303 §5), and moves with the migration of ADR-0400.

### Consequences

- Good, because the inside-or-outside answer of a contact is one value, written once from the
  path the driver produced, and no geometry enters it.
- Good, because an open menu changes what a tap under it does and nothing else: a scroll, a
  drag and a raw `Listener` behave as they do without the menu.
- Good, because a pointer and a screen reader are stopped by the same region, and whoever
  asked hears that the activation was stopped.
- Good, because the rule "a contact held on its down is no tap" has one owner, the arena, for
  detectors and for regions.
- Bad, because a widget that acts on a raw `Listener`'s `Up` is not stopped by a consuming
  region. Such a widget is a detector written by hand; `GestureDetector` is the form a
  consuming region stops.
- Bad, because the binding's down path gains work: one pass over the path for membership, one
  liveness question per registered region, and one arena question.
- Bad, because the act schema of `flui-protocol` gains a value, an expectation that changes
  with the code that reports it.
- Neutral, because a region reacts on `Tap` or on `Down` by its own choice: the event carries
  the phase, and the registry prefers neither.
- Neutral, because a second, nested set of regions is not expressible. No use was found for
  one.

### Confirmation

The compiler and clippy:

- `TapContact::end(self, ..)` takes the record by value.
- `SemanticsAction::acts_on_target` has one arm per variant under
  `#[deny(clippy::wildcard_enum_match_arm)]`.
- `SemanticsActionInvocation::invoke` is a disallowed method outside the door.
- The registry's entry type has no field for a callback or a flag.

Tests, by name. The first table is the eight failures the first design allowed:

| Failure | Ruled out by |
|---|---|
| An action without a class | `acts_on_target`'s match; `every_semantics_action_has_a_tap_class` pins the two lists over `SemanticsAction::ALL`; `a_scroll_action_outside_a_consuming_region_still_runs` |
| A stopped activation reported as run or as a missing node, or decided by a panic | `ActivationOutcome`; `a_consumed_outside_activation_does_not_run_its_action`, `a_consumed_outside_activation_is_reported_as_consumed`, `a_panicking_region_callback_still_decides_the_activation` |
| Tests on a door applications do not have | §7; the activation tests run through the runtime's dispatch and `Tester::semantics_action` |
| Liveness that drops a field under its own popup, or keeps a region nobody sees | `a_field_under_its_own_popup_still_hears_a_tap_outside_both`, `a_region_on_a_covered_page_hears_no_outside_tap`, `a_region_on_a_branch_that_is_not_shown_hears_no_outside_tap`, `a_region_under_an_offstage_parent_hears_no_outside_tap` |
| Membership read from a pruned path; a contact that ends unheard or twice | `TapContact::end`; `a_first_click_inside_a_region_is_inside_it`, `a_click_that_only_activates_its_window_reaches_no_region`, `a_contact_that_ends_without_an_up_reports_cancel_once` (one row per cause of §3's table), `an_up_is_classified_against_the_path_of_its_down`, `a_region_mounted_during_a_contact_hears_nothing_of_it` |
| A press on a field's own overlay dismissing the field | `pressing_a_selection_handle_is_inside_the_fields_region`, `tapping_the_selection_toolbar_is_inside_the_fields_region` |
| A rebuilt region acting on what it was first built with | the entry type; `a_rebuilt_region_uses_its_new_callback_and_consume_flag` |
| A down that stops a fling reported as a tap | `a_contact_held_on_its_down_reports_down_and_up_but_no_tap` (rows: a scrollable touched while it moves, a double tap's bounced down) |

The rest of the decision:

- Classification: `a_tap_on_an_overlay_above_a_region_is_outside_it`,
  `a_tap_on_an_empty_part_of_a_region_is_inside_it`,
  `a_tap_on_a_second_field_is_outside_the_first`,
  `a_tap_inside_a_group_member_is_inside_every_member`,
  `a_tap_inside_a_popup_is_inside_its_opener`.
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
- `harness_tap_region_marks_its_hit_entry_and_joins_the_hits_below` is the render object's
  harness row.

An outside tap from touch, mouse and stylus on each host, and a first click on an inactive
macOS window, are runs owed on devices: rows of `crates/flui-native/platform-parity.toml`.

## Pros and cons of the options

### 1. A registry in the binding, a record per contact, a hold, one door

- Good, because the binding is where the hit path of a down already is, unpruned, and where
  every end of a contact already passes.
- Good, because no frozen crate changes: `RenderBox::metadata()` and `joins_hits_below` exist.
- Good, because the consuming region reuses an accepted arena rule (ADR-0208 §2 rule 4) and
  the default win's "claims nothing" (rule 5), with no new arena concept.
- Good, because one registry per presentation needs no ancestor lookup and no wrapper around
  the application, and a test mounts a region with no scaffolding.
- Bad, because the binding's down and its four route-destroying functions each gain a call.
- Bad, because the activation route needs a new public function, a new outcome and a schema
  value, in four crates.

### 2. A surface render object that caches hit results

- Good, because the whole feature is two render objects and no binding change.
- Good, because a subtree can scope its own regions with a nested surface.
- Bad, because it needs the hit path inside a pointer handler, which the protocol does not
  carry: a change to `flui-rendering`, a frozen crate.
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
- Bad, because Compose's popup shows what follows. Its outside test is the popup window's own
  bounds (`PopupLayout.onTouchEvent`: `ACTION_DOWN` outside `width` and `height`, or
  `ACTION_OUTSIDE`), so the button that opened the popup is outside it, and a click on that
  button dismisses the popup and then reopens it; the outside click is passed to the content
  below unless the popup is focusable; and on desktop a secondary click does not dismiss
  ("More information").

### 4. Classify at the down and at the up, act where they agree

- Good, because a press that starts inside and ends outside, or the reverse, dismisses
  nothing. The HTML Standard stores the popover under the `pointerdown` and hides only when
  the popover under the `pointerup` is the same one.
- Good, because the opener counts as inside by a rule, as the invoker of a popover does there.
- Bad, because it needs a second hit test at the up. A region that moved, mounted or left
  between the two events changes the answer, and a menu that closes on the down is gone when
  the up is tested.
- Bad, because FLUI already has the stronger form of the same guard: a contact that travels
  past its slop is no tap, wherever it ends, and the up is classified against the path of the
  down. The second test would add cost and a second answer for the same contact.

### 5. Consume by claiming the contact

- Good, because it is one line: Flutter adds a member and resolves it accepted
  (`tap_region.dart:403`).
- Good, because nothing under an open menu moves, which some menus want.
- Bad, because a claimed hand-off sends `Cancel(Claimed)` to every other `Listener` on the
  route (ADR-0208 §2 rule 5) and makes every moving member lose: a scroll that starts outside
  the menu does not scroll, and a selection drag in a field under it stops at the down.
- Bad, because the registry's member is fed by no route target, so a claim has no owner to
  hand the contact to.

### 6. Liveness from the navigator

- Good, because the navigator already knows which page is current.
- Bad, because Flutter's first form, a navigator observer, missed shell routes and branch
  switches and left stale regions (flutter/flutter#155297's thread).
- Bad, because its present form reads `ModalRoute.isCurrentOf` when the render object is
  built and drops the outside callbacks of a region whose route is not current
  (`tap_region.dart:576`). A region on the page under its own popup route is such a region,
  so a field under its own menu hears no outside tap.
- Bad, because it is a copy of "which page is current" kept on the region, refreshed by a
  rebuild, and it says nothing of a region that is off stage on the current page.

### 7. A tap from the arena's winner

- Good, because "tap" would mean one thing for a detector and a region.
- Bad, because a region would hear no tap when a detector under the pointer won, and a tap
  on a button outside a menu is the case a region exists for.
- Bad, because a region would hear no tap where no detector is on the path at all.

## More information

Flutter, `flutter/flutter@f452c9e27c91f76dd73ca2dceeee52d647147d54`
`packages/flutter/lib/src/widgets/tap_region.dart`:

- `:354` handles `PointerDownEvent` and `PointerUpEvent` and nothing else; `:363` classifies an
  up against the result cached for the entry of the down.
- `:403` consumes by adding a member to the arena and resolving it accepted.
- `:240` listens for the `tap` and `longPress` semantics actions only, hit-tests the centre of
  the node's rectangle and calls the down callbacks with a synthetic `PointerDownEvent`. The
  comment at `:235` records that `consumeOutsideTaps` cannot stop a semantics action.
- `:576` gates the outside callbacks and the consume flag on `ModalRoute.isCurrentOf`.

Flutter's tracker, read 2026-12-08:

| Thread | What it records | Where this decision answers it |
|---|---|---|
| [#138190](https://github.com/flutter/flutter/issues/138190) | `onTapOutside` fires on the down only, so a drag that starts outside a focused field unfocuses it | §1: the phase; a drag reports no `Tap` |
| [#136706](https://github.com/flutter/flutter/issues/136706), [#139555](https://github.com/flutter/flutter/issues/139555) | A region saw only the primary button; a menu opened by a secondary click did not close on a secondary click outside | §1: every button is reported |
| [#175606](https://github.com/flutter/flutter/issues/175606), [#177992](https://github.com/flutter/flutter/issues/177992) | The iOS embedder answers a scroll-to-top with a fake touch at the origin; on iPadOS 26.1 a tap near the top edge then arrives twice, and overlays close as they open | §1: a host action without a contact is never a pointer at an invented position |
| [#135327](https://github.com/flutter/flutter/issues/135327) | The click that closes a menu also runs the handler beneath it | §4: the hold |
| [#128317](https://github.com/flutter/flutter/issues/128317) | A region around a dropdown cannot cover its menu, which is a route outside the subtree | §5: the popup's group |
| [#112924](https://github.com/flutter/flutter/issues/112924) | A tap on blank space inside a region is not inside it when the child takes no hit | §2: the region is on the path wherever the point is inside its box |
| [PR #155297](https://github.com/flutter/flutter/pull/155297) | Outside taps reached regions on other routes; the observer form missed shell routes and branch switches | §3: liveness |
| [PR #183093](https://github.com/flutter/flutter/pull/183093) | With semantics on, a web click became a semantics action and passed the regions by; the fix hit-tests the node's centre, cannot stop the action, and a reviewer asked whether a tap can then be handled twice | §6 |
| [#144221](https://github.com/flutter/flutter/issues/144221) | A tap that stops a fling does not reach the child under the finger; the tap handler around the scrollable runs instead | §4: a held contact is no tap, for a detector (`hold_on_down_beats_tap_and_long_press_not_drag`) and for a region |

Compose, `androidx/androidx` branch `androidx-main`,
`compose/ui/ui/src/androidMain/kotlin/androidx/compose/ui/window/AndroidPopup.android.kt`,
`PopupLayout.onTouchEvent`, read 2026-12-08 without a commit pin. The reports are forum
threads, not tracker entries: a click on the opening button dismisses and reopens the popup
(<https://slack-chats.kotlinlang.org/t/15971978/i-have-a-button-that-opens-a-popup-when-i-click-on-the-butto>),
and a secondary click does not dismiss, with a focusable popup as the way to block what is
below
(<https://slack-chats.kotlinlang.org/t/16645927/is-it-expected-behavior-or-a-bug-that-popup-with-dismissoncl>).

SwiftUI has no outside-tap primitive. Its own presentations record the consume defect: a tap
outside an open `Menu` dismisses it and runs the control under the tap
(<https://developer.apple.com/forums/thread/709795>), and a tap outside a `confirmationDialog`
on iPad does the same (<https://developer.apple.com/forums/thread/720480>, FB11813464).

The HTML Standard, "Popover light dismiss"
(<https://html.spec.whatwg.org/multipage/popover.html#popover-light-dismiss>): the "popover
pointerdown target" is set at `pointerdown` and compared at `pointerup`; "topmost clicked
popover" counts a click on a popover's invoker as a click on the popover.

Revisit when a use appears for a second, scoped set of regions in one presentation, when a
host first produces an action without a contact, or when the pipeline carries the hit path to
a handler for another reason, which would reopen option 2.
