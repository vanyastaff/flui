# flui-semantics architecture

The fifth tree: the accessibility tree assembled from the render tree and
exported to the platform through AccessKit. Layer rules and the crate's place in
the workspace DAG live in [`docs/architecture.md`](../../docs/architecture.md) and
this crate's `[package.metadata.flui] layer`; this file
records the per-decision rules that would otherwise read as drift.

Cross-crate protocol decisions belong in an ADR (`docs/adr/`). What belongs here
is a decision local to this crate: a translation rule, a precedence, a payload
shape.

## Mapping decisions

### Rejected drafts destroy executable ownership under the caller's containment

`SemanticsConfiguration::retire` lends each action handler to the caller's
existing `RecoveryScope`. Configuration attributes and storage buffers are
ordinary destruction; handler destructors run under that scope (ADR-0281). Rendering
uses this operation after a draft validation failure, whose typed error stays
authoritative. `harness_rejected_semantics_drafts_preserve_the_error_and_destroy_the_callbacks`
in flui-objects checks single and competing capture risks, forced merge, overwritten
receiver actions, blocked/custom actions, unchanged publication and subsequent
retry through the real frame pipeline. `registered_action_handlers` lends all raw
handler ownership to assembly, independent of dispatch authorization. Rendering
pins those handles before any fold can overwrite or filter them, through the
complete pass verdict and across a second walk. Healthy temporary pins retire
after publication and phase completion; arbitrary description before return and
old published-tree destruction retain their existing boundaries (ADR-0223).
The public
`configuration_capture_retirement_preserves_first_failure_and_healthy_destruction`
also exercises normal and custom action captures on the healthy path, preserves
the first destructor failure and retires a subsequent healthy configuration.
`harness_accepted_semantics_drafts_retire_filtered_callbacks` verifies that a
successful assembly releases filtered callbacks normally and keeps published
callbacks only until their owner retires.

### Authored regions have independent accessibility identities

[ADR-0223](../../docs/adr/ADR-0223-authored-semantics-regions.md) distinguishes
render-boundary origins from allocated region origins. `SemanticsNode` encodes
that choice as one private enum. A presentation-owned `SemanticsIdentitySource`
mints synthetic IDs as generational slot keys over a `GenSlots` ledger, and their
published form sets the packed key's reserved domain bit, which no render ID
carries ([ADR-0320](../../docs/adr/ADR-0320-packed-keys-reserve-their-top-bit-and-synthetic-semantics-ids-set-it.md)
§2). A released ID's slot returns only under its next generation, a stale or
second release changes nothing, and a slot at its last generation closes.
`a_released_identity_returns_its_slot_under_a_new_generation`,
`a_synthetic_identity_never_aliases_a_render_identity`,
`synthetic_identity_exhaustion_never_wraps_or_partially_reserves` and
`a_slot_at_its_last_generation_closes_at_its_release` pin it. Region actions use the same
rooted-node and delivered-offer validation as render boundaries.

A host authors four lists of regions, each a key namespace of its own: what is read in place of its label
(`SemanticsRegions::label_parts`, ADR-0590 §2), before its children, after
them, and among them (`SemanticsRegions::among_children`), where each entry names the slot of the
child it is read before
([ADR-0452](../../docs/adr/ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)
§6). A paragraph writes its text there, so a widget among the words is read in its place. The walk is
`flui-rendering`'s, and `regions_among_children_are_read_between_them` pins it. A document lists a text
nested in another right after it (`a_document_lists_a_text_nested_in_a_text_after_it`).

### Scroll ranges retain their actual axis

[ADR-0157](../../docs/adr/ADR-0157-native-scroll-range-actions.md) carries the
foundation `Axis` beside offset and bounds through configuration and export. AccessKit emits X for horizontal sources and Y for vertical sources.
Axis-neutral authored scalar metadata retains the vertical fallback; merging a
child's range takes its axis together with the values. The mounted widget row
`scrollable_accessibility_ranges_follow_the_actual_axis` checks both axes,
absence of orthogonal metadata and later offset republication.

### System settings belong to the host

Semantics collection and platform delivery remain presentation-owned. System
preferences are observations from the host's `SystemPreferences` source
(ADR-0172), not a constant-backed flag set in this crate. Consumer fallback
and policy belong to the runtime and widgets that apply each observation.

### Descendant reveal snapshots retain current ownership and geometry

[ADR-0168](../../docs/adr/ADR-0168-descendant-reveal-through-scroll-ancestors.md)
defines the render/semantics/Scrollable contract. Automatic reveal uses actual
ancestor handlers with separate unclipped root-logical geometry and a published
scroll-position basis. Detached descendant-reveal invocations validate weak per-tree membership
for the target and its full ancestor path; clones carry no authority, and
replacement, reparenting or mutable geometry access revokes stale snapshots.

Invocation and intentional snapshot destruction retire each callback separately
outside pipeline borrows. The first failure remains authoritative; remaining
user ownership is retained, live ancestor delivery continues, and healthy
destruction still runs. Public family
`descendant_reveal_snapshots_preserve_identity_failure_and_recovery` checks stale
paths, single/competing body failure, recovery and healthy/failed capture
retirement, including an uninvoked last-owner snapshot.

### Failed incremental publication keeps delivery pending

The published-node mirror and published focus advance only after the platform
callback returns successfully. A callback panic propagates to the caller; dirty
nodes remain pending, so retrying the same input delivers its changed payload
and focus. Removed identities count as absent while the update is diffed, but
leave the mirror only once it is delivered: a rejected removal leaves the
adapter holding the child, and the dirty parent's changed child list still
differs from the delivered mirror and therefore retries. Focus claimant bookkeeping describes current
tree state rather than delivered state and may likewise advance before delivery.
The callback may have accepted an update before panicking, so retries can repeat
delivery; this boundary promises progress, not exactly-once delivery.
`failed_incremental_delivery_preserves_retry_and_progress` checks failed label,
focus, and removal updates, a retry without further mutation, an idle flush,
and a subsequent independent change.

### Publication does not wait for the frame to be shown

The semantics phase publishes its update when the tree is assembled, before the frame's scene is
submitted, and no verdict of the submit takes it back or holds it. A frame the sink fails, refuses
or withholds leaves the tree ahead of the screen until a later frame is shown.

The two are not tied on purpose. A person who reads a window through a screen reader does not need
its pixels: a tree that waited for them would freeze when the GPU is lost or keeps refusing, and
would say nothing of a window nobody shows. The published nodes are also the ones an action
resolves against, and an action reaches the current tree. Flutter keeps the same order: it sends
semantics right after compositing and waits for no rasterizer (`flutter/flutter@3.50.4`,
`packages/flutter/lib/src/rendering/binding.dart:691-699`).
`a_frame_nobody_saw_is_still_told_to_assistive_technology` (flui-runtime's `contracts`) holds it
for each verdict that shows nothing.

### Action resolution admits what the current tree serves and the delivered update offered

`SemanticsOwner::resolve_action` admits a request only when two things agree:
the current rooted tree can serve it, and the node as the last delivered update
showed it (the published mirror) offered it. Neither alone is enough. Only the
current tree holds handlers, so the mirror cannot decide by itself: running the
handler of a node that has since changed would act on captures the widget has
retired. The current tree alone admits what the adapter was never shown: after
a callback panic leaves an update undelivered, a request could reach an action
no assistive technology offered, or be read under a meaning the adapter never
presented. So every check is applied to both. The requested action must be one
the delivered node advertised (`accesskit_translation::offered_as` names the
AccessKit action a request answers: a numeric write arrives as `SetValue`, a
disclosure transition as itself), which also carries the delivered expanded
state, since a node advertises only the transition its state allows. A
numeric value must lie in the current range and in the delivered minimum and
maximum. A `SetValue` text goes to the numeric handler of a range with no text
handler, and to the text handler otherwise; the delivered node decided which
one the platform meant, so a text is refused while the current node would route
it to the other kind, in either direction. Which handler a write reaches is not
in the AccessKit payload, so the mirror records it beside each node's custom
actions, once that node is delivered. A reveal is refused while either node is
hidden, whether ancestors or the node's own handler would serve it; a custom
action must be the one delivered
under its id, compared by identity (mapping decision 1). A node an update on
record did not carry is `NodeNotFound`, since the adapter cannot have offered
anything on it. With no update on record (nothing published yet, or
`schedule_full_publish` forgot what a reconnecting adapter holds) the current
tree alone decides, as there is nothing to contradict. A replacement callback
that panics on its first update installs nothing, so the previous adapter's
mirror stays in force rather than becoming "no update on record". The refusal lasts until
the next successful publication advances the mirror. The in-process wire read
projects the current tree, so across a failed publication an agent can be
refused an action it read; that is the safe direction, and it clears with the
same publication.

`a_failed_publication_admits_only_what_both_nodes_offer` (`tests/incremental_flush.rs`)
rejects an incremental update for a disclosure whose state changed, a button
replaced by a paragraph, a moved numeric range, a text field turned into a
numeric-only range, an added child and a reveal target whose visibility
changed, then checks that an action only the rejected node offers and one only
the delivered node offered are both refused, and that the next accepted
delivery admits what it carried. Its other rows cover a rejected removal whose
child is restored before the retry (still actionable), a range whose only value
handler changed kind either way (a text write reaches neither), and a
replacement callback that rejects its first update (the installed adapter's
mirror still decides).

### Parent-specific detachment preserves both sides of a link

`SemanticsTree::remove_child` detaches only a child whose current parent is the
live parent supplied by the caller. A stale or different parent is a no-op;
clearing the child's actual parent in that case would leave its old parent's
children list pointing at it and defeat `add_child`'s automatic reparenting.
`detaching_checks_the_actual_parent_and_preserves_reparenting` exercises the
owner wrapper, refused detachment, reparenting, published parent child lists,
and a successful detach followed by reattachment.

### 1. One role per node; a forced merge keeps the more specific one

**Rule.** [ADR-0206](../../docs/adr/ADR-0206-typed-semantics-attributes.md): a node has one
`SemanticsRole`, interactive kinds included (`Button`, `CheckBox`, `RadioButton`, `Switch`,
`Link`, `Slider`, `Image`, `Heading`, the text-input kinds), and typed `States`. Two
configurations that each declare the same state form separate nodes, and so do two that each
declare a role, unless the lower one names a control it is inside (button, link,
checkable control, menu item, tab, option, tree item) and is content that carries only a name
(image, heading, text-level role): the control's node takes it and its name, through any
configuration between them that forms no node and has no role or such a role
([ADR-0332](../../docs/adr/ADR-0332-a-control-takes-the-content-roles-beneath-it.md),
`names_a_control`, `can_absorb`, `can_join`, `can_stay_beside`). A meter or a progress bar
keeps its node: a
control cannot publish its range. A state declared `false` counts, so a node's shape does not depend on
its current values. A forced merge (`MergeSemantics`) cannot separate them and takes the role
by `more_specific_role`: an authored structural role (tab, list item, dialog, …) over any
interactive kind, then a checkable role, then `Button`, then link, text field, slider or other
value control, then content (image, heading, a text-level role, or a read-only value such as
`Meter` or `ProgressBar`); on a tie the receiver keeps its own. States merge by their type's
rule: every state (`toggled`, a yes/no state, `Invalid`,
`Current`, `HasPopup`, `AutoComplete`, an orientation) as the receiver declares it, else as
the contributor does, so a disabled tile is not enabled by a part that declares itself enabled
and a field that passed validation is not failed by a part; a forced merge then takes `toggled`
and `selected` from the part that owns the action changing them, and `enabled` from the part
whose handler its click runs (below).
`Invalid::False` is a declaration:
two fields that each validated form two nodes (`a_passed_validation_counts_as_declared`).
The roles `Generic` and `Presentation` declare a node to mean nothing: it publishes as a
container, and its label does not make it static text as a node without a role would.

A scrollable's metrics (position, axis, extents) are one group: either side declaring any of them
conflicts with the other declaring any, and a forced merge keeps the receiver's group whole or
takes the contributor's whole. A node's place in a set merges per field ([Where a node sits in a
set, a tree and a table](#where-a-node-sits-in-a-set-a-tree-and-a-table)).

The language is of words, so the first one stated does not win (ADR-0590 §1). A node keeps its
author's language, which holds for all it takes, apart from that of its words, and the latter
survives a merge only where the words of both sides are in it (`src/configuration/language.rs`).

A standard action changes one group of a node's attributes, its subject (`ActionSubject` in
`src/action_subject.rs`): `Click` changes `toggled`, else `selected` (each where the published role
announces it), else a click-only
`expanded`, else nothing the node publishes; `Expand` and `Collapse` change `expanded`; the step
actions change the numeric range, else the scroll group; the scroll actions the scroll group;
`SetValue` the value, the text-selection actions the text, `Focus`/`Blur` the focus states, the
tooltip actions the tooltip. An ordinary merge never has two suppliers for one group or one
action, so it takes every action it is offered. A forced merge (`SemanticsConfiguration::forced_merge`)
first reads every part it will absorb and plans each subject's owner: the part whose declaration
the node publishes (for `toggled` and `selected`, the part whose role the node publishes when it
declares the state, else the first that does). An owner that acts on its subject (registers one
of its actions, a blocked one included, or declares itself disabled) supplies every handler of
it and nobody else does, so a scrollable at its end offers no further step and a blocked or
disabled radio no click; any other action keeps the first handler in fold order, the receiver's
own first. The node's `enabled` is that of the part whose handler its click runs, where that part
declares one; a click-only disclosure is one that registers `Click`, so a header disabled into
registering nothing takes no click from a button beside it. A fold records the
subjects whose owner acted but offered nothing, so the fold one level up reads it the same way
(ADR-0392).
A node offers any number of custom actions, each added with its label and
its own handler, and two sets of them share a node. Their `CustomActionId` is the action's place
in the node's list: a merge appends the contributor's after the receiver's and so renumbers them,
but a handler always receives the id its own configuration gave the action, so a widget that
registered several actions behind one route still knows which ran. A handler answers whether what it was
asked for is so (`ActionOutcome`), and that answer is what whoever asked is told. A focus already held and an
element already in view are `Performed`; an action that is off, a step on from the end, a focus that was refused
and a field that has gone are `NotPerformed`, which an agent reads as `declined`. A request runs only while its
id still names the action the last delivered update offered there, compared by identity — the
same handler allocation, held weakly, the same own id and the same label — never by label alone,
so two same-labelled actions that trade places are told apart; an id whose place now holds
another action, or none, is refused. The record holds what the delivered update offered: a
blocked node offered none, and a full update records only its rooted, addressable nodes. One
`Semantics` widget routes all its actions through one handler, so within it a label names one
action: a repeated label replaces the earlier action in place. Removing `CustomAction` removes
every custom action.

**Why.** One role per node is AccessKit's, Chromium's and ARIA's model: the role sent to the OS
is the one the node declares, and a node that is two things at once is not representable. The
precedence settles the merges a widget cannot avoid: `MergeSemantics` over a `ListTile`
carrying a `Radio` is one radio button, not a button, and a structural role (a navigation tab
that is also tappable) stays structural. Outside a forced merge two controls are two nodes: a
button configuration over a `Radio` publishes the button and the radio, so neither is lost.
Content beneath a control is its name, not a second stop: a button over a labelled image is
one button with that name, as in Flutter. A read-only value ranks as content because it carries no action:
a meter merged with a button would otherwise publish the button's actions under a role that
announces none. A group mixed from two sources would publish a position from one scrollable
against another's extents.

A node that merges its own descendants keeps its node inside an outer merge
(`nested_merge_semantics_keeps_its_own_node`): a card merging its content still lets a screen
reader stop on the tile inside it.

**Test.** `a_control_named_by_its_contents_takes_content_roles`,
`role_precedence_settles_forced_merges`, `state_merge_precedence`,
`a_forced_merge_keeps_one_scroll_group`, `collection_places_conflict_one_by_one`
and `a_forced_merge_keeps_custom_actions_with_their_handler` in `configuration.rs`;
`custom_actions_publish_with_their_ids` in `accesskit_translation.rs`;
`custom_actions_run_their_own_handler_until_stale` in `owner.rs`;
`merged_custom_actions_each_reach_their_own_handler` and
`a_merged_action_runs_the_control_whose_state_it_announces` in `crates/flui-widgets/tests/semantics.rs`;
`a_forced_merge_plans_each_action_by_its_owner`, `an_ordinary_merge_keeps_its_actions` and
`every_action_names_its_subject` in `flui-semantics`;
`merge_semantics_over_a_tile_and_radio_announces_as_one_radio_button` in
`crates/flui-material/tests/list_tile.rs`; `a_mounted_radio_announces_as_a_radio_button` in
`crates/flui-material/tests/radio.rs`; `compatibility_rules_for_modeled_fields` for the
conflict rows; `nested_merge_semantics_keeps_its_own_node` in
`crates/flui-rendering/tests/semantics_assembly.rs`.

### 3. Semantics assembly is one walk that keeps what did not change, and the tree reaches the OS through AccessKit

**Rule.** The `SemanticsOwner` lives on `PipelineOwner` as `Option<SemanticsOwner>`, created
when semantics is enabled and disposed when it is disabled.
Assembly runs in the existing post-paint semantics phase (`run_semantics`,
`crates/flui-rendering/src/pipeline/owner/semantics.rs`):

- Each render object describes itself through `describe_semantics_configuration`; non-boundary
  configuration merges up into the nearest node-forming ancestor with
  `SemanticsConfiguration::absorb`; `is_merging_semantics_of_descendants` collapses a subtree
  into one node; `excludes_semantics_subtree` and a per-child `visits_child_for_semantics`
  drop children from the walk.
- Geometry composes each parent edge through `RenderTree::child_step` (`flui-rendering`),
  using the committed placement of the child and the parent's current paint transform. Node bounds,
  unclipped reveal bounds and parent clips are projected into root coordinates
  before clipping; there is no second source of node geometry.
- A node's rects are in a coordinate space of its own, whose place in its parent's is its
  `origin` ([ADR-0483](../../docs/adr/ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md) §1).
  Content that moves as a whole changes the origin of one node, and `SemanticsTree::window_rect`,
  `window_reveal_rect` and `window_origin` give a reader window coordinates.
- A pass walks from the root and keeps every subtree nothing changed in: its nodes stay in the
  arena under their ids. A change that is not seen from above replaces the changed nodes in place
  and leaves the rest of the tree unread (ADR-0483 §2). In debug builds with the `testing` feature
  a pass that kept anything is compared with a walk that keeps nothing, and a difference panics.
- `accesskit_translation.rs` maps the owner's tree to AccessKit updates with stable
  `AccessibilityNodeId`s; `flui-native` hosts the AccessKit adapters per backend.
- `platform.rs` holds `PlatformAccessibility`, the capability those adapters implement and the
  UI runtime holds per window (ADR-0082 §2). It names only AccessKit types, never a semantics type:
  what crosses it is already translated.

**Incrementality.** The observable `SemanticsNode` tree is the contract; incrementality is what a
walk of the render tree may leave out, decided from a record of what each subtree was computed
from, not a per-node fragment state machine. Freshness is mark-driven: what is neither marked, laid
out again nor under something that changed keeps its last published value.

**Publication is a tree or nothing.** AccessKit assumes a tree, requires one node per id, and
rejects a full update with a node no parent lists; the public node APIs can build a cycle, a
child under two parents, an unattached node, a node with no identity or two nodes with one
identity. The published set is the root's walk over addressable nodes: a node with no stable
identity is not published and neither is its subtree, since its parent lists none of its
children. A full update built from that walk refuses a node reached twice and two of its nodes
sharing an identity; an unattached node is simply left out, even when it shares a published
node's identity. An incremental flush carries every node that changed, those a change adds or
whose children list it changes included, and resolves what they name against the tree the adapter
holds once the update is applied (ADR-0483 §6). A tree with an edge its own operations did not
make, an unaddressable node or an aliased identity takes the validated full publish, since a diff
could carry the unattached alias's payload under the published id; so does a changed root. Every
other change costs what is dirty, the children of the dirty nodes and those of the clipping nodes a
dirty one moved in, gone over for the ones that came into reach (ADR-0483 §7). Everything an update
names stays inside the set the adapter holds: focus is resolved among published nodes, a relation
names only published targets, and neither a dirty node nor a clean relation source the root does not
reach is translated.

**Actions resolve over the set publication carries.** `resolve_action` walks the same rooted,
addressable nodes of the current tree, so a request naming a node that left that set
(unattached, or moved under a node with no identity) is `NodeNotFound` and reaches no handler.
Two rooted nodes with the requested identity are `AmbiguousNode`, even while the adapter still
shows the last update that held one of them: a pass forms the nodes it describes anew, so nothing ties
the published identity back to either node, and running one would be a guess. The refusal
lasts until the alias clears and the next flush publishes again.

**Test.** `tests/incremental_flush.rs`: `a_child_under_two_parents_is_not_published`,
`a_cyclic_tree_is_not_published`, `a_cycle_after_publication_is_not_published`,
`a_full_update_leaves_out_unattached_nodes`, `an_unaddressable_node_leaves_out_its_subtree`,
`an_aliased_identity_publishes_nothing_until_it_clears`,
`an_unattached_alias_does_not_withhold_the_tree`, `an_unattached_focus_claim_does_not_steal_focus`,
`a_relation_to_an_unattached_target_names_nothing`,
`an_unattached_relation_source_stays_unpublished` and
`an_action_under_an_unaddressable_node_is_not_found`.

**Modal blocking is structural, not paint-ordered.** No render object blocks "previously
painted siblings". A modal route's overlay entry tells `RenderTheater` how many entries below it
to skip for semantics (`flui-widgets` overlay, "Modal entries"), and the dialog's own node carries
the `modal` state, published as AccessKit's `modal`. Test:
`a_shown_dialog_hides_the_page_beneath_from_assistive_technology` in
`crates/flui-material/tests/show_dialog.rs`;
`harness_theater_semantics_blocked_entries_stay_laid_out_but_unannounced` in `flui-objects`.

**Not implemented.** Sibling merge groups beyond configuration-conflict marking.

### 4. Static text carries its text as its AccessKit value, and a value it also has joins it

**Rule.** A node that resolves to `Role::Label` (mapping decision 1's static text) publishes
its label as the AccessKit label *and* as the value; a node that also carries a FLUI value
publishes `"{label}\n{value}"` as the value. Every other role publishes label and value as
they are.

**Why.** AccessKit's contract for `Label` is that its text is its value
(`accesskit_consumer::Node::label_comes_from_value`): the UI Automation and AT-SPI adapters
take a label node's name from the value alone, so a text published only as a label had an
empty name for Narrator and Orca. The AppKit adapter falls back to the label, which is why
VoiceOver read it and the macOS check passed. Keeping the label as well leaves queries by
label (`flui_testing::a11y`, the harnesses) unchanged.

AccessKit's `Label` has one text slot on UIA and AT-SPI, so the label and the value are
joined with a newline, the same separator used when merged labels are concatenated.

**Test.** `advertised_actions_follow_the_uia_patterns` in `src/agent/tests.rs` reads a static
text's name through `accesskit_consumer` the way the adapters do. For the joined label and value:
**Unasserted:** no test pins this.

### 5. The ADR-0080 tools reach FLUI through AccessKit's Windows adapter: `expand`/`collapse` are discrete, with a click fallback

**Rule.** [ADR-0203](../../docs/adr/ADR-0203-semantics-vocabulary.md): `SemanticsAction` follows
`accesskit::Action`, and `semantics_action_for` names every AccessKit action. A handler receives
an `ActionCall`, the action fused with exactly its payload; `semantics_action_request_for`
decodes a platform request into one or refuses it with `ActionDecodeError` (a missing or
mismatched payload, an unrouted action, an id FLUI never publishes) before any handler runs.
The tools an agent calls (ADR-0080, `flui_protocol::wire::ActionName`) arrive through
accesskit_windows 0.35.0 as: `invoke`, `toggle` and `select` → `Click`; `set_value` →
`SetValue` with its text, or `SetNumericValue` with its number when the request carries
`ActionData::NumericValue` (a slider through UI Automation's `RangeValue`) or, on the wire,
when the node publishes a numeric value; `focus` → `Focus`; `scroll_into_view` →
`ScrollIntoView`; `expand` and `collapse` → `Expand`/`Collapse` (ADR-0124). `show_context_menu`,
which no UI Automation pattern offers, reaches `ShowContextMenu` on the wire alone.

A node that declares an expanded state (`States::expanded` is `Some`, as `Semantics::expanded`
sets it) advertises `Expand` while collapsed and `Collapse` while
expanded, never both. It advertises the transition when it registers the matching discrete
action; when it registers neither discrete action but has a click handler (the shape
`Semantics::new().expanded(false).on_click(..)` builds), it advertises the transition too, and
`SemanticsOwner::resolve_action` routes that request to the click handler as `Click`. A forced merge whose click changes a
merged `toggled` or `selected` drops a click-only `expanded`, so one click never also reads as a
disclosure (ADR-0392). The owner
admits an `Expand` or `Collapse` request, to a discrete handler or the click fallback alike,
only in the direction the node's current state allows (`disclosure_transition` in
`src/action.rs`); `tap_disclosure_transition` there is the one fallback predicate both
directions use.

**Why.** AccessKit does not count a node with an expanded state as invocable
(`accesskit_consumer` 0.39, `Node::is_invocable`), so the Windows adapter offers only the
`ExpandCollapse` pattern for it: without the fallback a click-only expandable node could be
neither invoked nor expanded by an agent or a screen reader. A discrete handler receives the
requested direction and sets that state, so repeated requests are idempotent. No other shipped
adapter (`accesskit_macos` 0.27, `accesskit_atspi_common` 0.20) emits `Expand`/`Collapse`.

**Limit.** The click fallback carries no direction to the handler. The adapter checks the
expanded state in its own copy of the tree and the owner checks the committed tree, and both
change only when the next frame publishes. Two `Expand` requests before then, or an `Expand`
right after an unpublished pointer tap, each run the click handler, so a click-only node can end
collapsed after an expand. A node that needs the direction registers its state and both handlers together with
`Semantics::expandable`.

**Value writes.** A value write's payload picks its handler: a string reaches `SetValue`, a
number `SetNumericValue`. A node advertises `SetValue`, and a numeric range is published
writable, when some write a platform can send it has a handler (`value_writable` in
`accesskit_translation.rs`): the numeric handler on a range, whatever text the range also
shows, and the text handler on a node without a range or on a range that shows text. The
adapters send both payloads independently: `accesskit_windows` 0.35 offers UIA's `Value`
pattern on a node with a text value and `RangeValue` on one with a numeric value
(its `node.rs`, `is_value_pattern_supported`, `is_range_value_pattern_supported`), and their
`SetValue` methods send `ActionData::Value` and `ActionData::NumericValue`; `accesskit_macos`
0.27 sends an `NSString` or an `NSNumber` from `setAccessibilityValue:`;
`accesskit_atspi_common` 0.21 sends `Value.CurrentValue` as a number. A range none of whose
writes has a handler is marked read-only, because AccessKit otherwise reports a slider writable
(`accesskit_consumer` 0.39, `Node::is_read_only`).

A string written to a range that has no text handler is offered to its numeric handler when
it parses as a finite number (`SemanticsOwner::resolve_action`), so a `50%` slider with only a
numeric setter takes a `Value`-pattern write of `40`, from a screen reader or from the desktop
server, which writes through `Value` ahead of `RangeValue`.

**Limit.** AccessKit has one read-only flag, which `accesskit_windows` reports as both
patterns' `IsReadOnly`, so a range that shows text and registers only one of the two handlers
is published writable through both. On a numeric-only range a `Value` string that is not a
number is refused; on a text-only range every `RangeValue` number is. Either refusal comes
after the adapter reported the write accepted. Marking the node read-only would hide the write
that works, which is the worse failure.

**Commands.** What the author offers by `custom_action` and the like is on the wire as `Node::commands`, the
labels an assistive technology offers them under, and `ActionName::Command` names one of them by its label.
It takes the route a screen reader's choice takes (`ActionData::CustomAction` with the node's own id), so a
row that a swipe archives is archived for an agent by the same binding, with no gesture to aim. A gate that
says no takes the label out of the list, and a label that is not in it is refused as `action_unsupported`
before any handler runs. Two commands of one label are listed twice and refused as `ambiguous`, since whoever
reads them cannot tell which is which. No id is on the wire: it says something to one run alone. A node that
is nothing else, with no role and no label, is a `Group` while it offers one (`resolve_role`): the filter
leaves a `GenericContainer` out, and nobody would be offered what it has. A group is not named by what is in
it, so whoever makes one of content it did not write gives it a `fallback_label`, published when neither the
content merged into the node nor a relation names it; a `GestureAlternatives` gives its `target`
(`a_row_is_named_by_its_target_unless_its_content_names_it` in the widget contracts). With its last command it is looked
through again, and a request for it then is refused as one of an element that is gone
(`a_command_is_read_and_done_by_its_label` in `src/agent/tests.rs`; `commands.rs` in the driver's tests).

**Test.** `every_wire_action_routes_to_a_semantics_action` (one row per `ActionName::ALL`) in
`src/agent/tests.rs`; `every_action_round_trips_through_accesskit` and `platform_requests_decode_to_their_typed_call` in
`accesskit_translation.rs`; `disclosure_requests_follow_the_expanded_state` in
`src/agent/tests.rs`, whose rows drive explicit and click-only nodes in both states through the
wire and platform paths to the handler that runs; `set_value_reaches_the_handler_with_its_payload`
for text and numeric `set_value`; `set_value_follows_the_value_pattern_precedence` in
`src/agent/tests.rs` for the handler each value shape runs;
`a_numeric_range_is_writable_only_through_the_handler_a_write_reaches`
in `accesskit_translation.rs` for range writability.

### 6. Every role maps to its own AccessKit role

**Rule.** [ADR-0203](../../docs/adr/ADR-0203-semantics-vocabulary.md): `SemanticsRole` holds
every non-abstract WAI-ARIA 1.2 role with an AccessKit counterpart, the editable-text kinds
and the desktop roles, and admits nothing else; `explicit_role` gives each, except `None`, an
AccessKit role of its own. ARIA's `separator` is AccessKit's `Splitter`, as in Chromium; an
indeterminate progress bar is a `ProgressBar` without a value.

**Why.** `SemanticsRole` lives in `flui-protocol` and is `#[non_exhaustive]`, so the match in
this crate ends in a wildcard and the compiler no longer catches a forgotten arm. A role
without an arm would silently publish as a label or a generic container, and two roles
sharing one AccessKit role would be indistinguishable to every assistive technology.

**Test.** `every_role_maps_to_accesskit` walks `SemanticsRole::ALL`: deleting the `Form` arm
makes it fail with `form maps to no AccessKit role`.

### Relations resolve through anchors at publication

**Rule.** [ADR-0205](../../docs/adr/ADR-0205-semantics-relations-by-anchor.md): a target declares
a `SemanticsAnchor`, a source holds `(SemanticsRelation, anchor)`, and both merge as unions. The
full path indexes the whole tree; the owner's `RelationIndex` keeps anchored nodes and relation
sources from dirty nodes, like the focus claimants, and an incremental flush re-translates every
clean relation source against the fresh index. Targets are published sorted, so an unchanged
relation diffs as unchanged.

**Why the clean sources are re-translated.** A pass can form a target anew under another
identity and leave its source's subtree untouched; diffing only dirty nodes would keep the old id.
Sources are few, and the mirror diff discards the ones that did not change; an incremental flush is
O(dirty + anchors + relation sources), and the scaling oracle counts all three
(`an_incremental_flush_counts_the_relation_work_it_does`).

**Test.** `relations_resolve_through_anchors_across_publication` in `tests/incremental_flush.rs`,
red with the clean-source loop removed.

### A live region's setting and atomicity are explicit, else implied by its role

**Rule.** `set_live_region(LiveSetting)` records the node's setting, and AccessKit's `live`
follows it. A node with no explicit setting takes the one ARIA gives its role: `Alert`
assertive, `Status` and `Log` polite, `Timer` and `Marquee` off. `set_live_atomic` decides
`aria-atomic`; undeclared, an `Alert` or a `Status` is atomic. Atomicity is published only on a
region that announces. Setting and atomicity are one group: two configurations that each declare
either form separate nodes, and a forced merge keeps the receiver's group whole. `busy` is a
state like any other and publishes AccessKit's `busy`.

**Why.** Live regions are how a change reaches a screen reader without the user moving to it.
An `Alert` that stayed silent until visited is not an alert. `Off` is published rather than left
out: an absent setting inherits an enclosing region's politeness and announces every tick.

**Test.** `live_regions_announce_at_their_politeness` in `accesskit_translation.rs`;
`a_shown_snack_bar_is_announced_as_a_polite_status` in
`crates/flui-material/tests/snack_bar.rs`.

### Announcements are a change of an announcer node's value

**Rule.** [ADR-0204](../../docs/adr/ADR-0204-synthetic-semantics-nodes.md) §4. A presentation's
pipeline keeps one `Announcements`: the queue and the two synthetic identities, minted from the
pipeline's identity source on first request and installed in every `SemanticsOwner` it creates.
The owner publishes two `Label` nodes, polite and assertive, live and atomic, as the last children
of the root, in both the full and the incremental path. A flush takes the pending messages of
each urgency as one value, one message per line, trims the zero-width spaces it ends in and appends
one when the value
would repeat what the node shows. A message leaves the queue when an update carrying it is
delivered, matched by the number it was accepted under, or when the full queue
(`Announcer::MAX_PENDING` per urgency) drops it, oldest first, for a later one, with a `debug`
event; a message longer than `Announcer::MAX_MESSAGE_BYTES` is refused with
`AnnounceError::MessageTooLong` before it is copied, and a route name past it is not spoken.
While the owner is disabled or disposed nothing
listens: `Announcer::announce` accepts and drops, and pending messages are cleared, so an
adapter that connects later is not read a backlog. An announcement with nothing dirty still
produces a frame: the presentation's frame gate reads `PipelineOwner::has_pending_announcements`,
and the semantics phase flushes an owner that needs it without assembling.

An agent reads the interface, not the announcer nodes: `read_wire` and `locate_wire` leave them
out by their identities. It hears announcements through the journal
(`SemanticsOwner::announcement_journal`, protocol `window.announcements`): each delivered
message is one entry with its urgency and the revision that delivered it, kept in the shared
queue so it outlives owner replacement; the last 256 are held and the rest counted as dropped.

**Why.** AccessKit 0.25 has no announcement API; every adapter announces a live region whose
value changes (macOS and iOS read `value`, not `label`). A queue owned by the owner would lose
accepted messages when accessibility is switched off and on, and a message committed before
delivery would be lost to an adapter that panicked. The bound keeps an announcer on another
thread from growing the queue without limit while its presentation produces no frame.

**Test.** `announcements_reach_the_live_region_value`, `a_repeated_announcement_changes_the_value`,
`a_failed_delivery_keeps_the_announcement`, `an_announcer_queues_then_requests_a_frame`,
`an_agent_neither_reads_nor_locates_the_announcer_nodes`,
`the_agent_journal_holds_each_delivered_announcement`, `a_full_queue_drops_the_oldest_message`,
`a_message_longer_than_the_bound_is_refused`, `messages_accepted_during_a_delivery_outlive_its_commit`,
`the_agent_journal_counts_what_it_no_longer_holds` in
`tests/announce.rs`; `an_idle_presentation_speaks_an_announcement` in
`crates/flui-runtime/tests/contracts/announce.rs`.

### The screen reader's cursor is reported in, never published

**Rule.** An adapter whose `assistive_focus_support()` is `Reported` calls the listener it was
given with the node the assistive technology's cursor moved to, or `None` when it left the tree.
The presentation queues the move in its owner inbox, and the drain hands it to
`PipelineOwner::move_assistive_focus`. The pipeline keeps one `AssistiveFocus` across the
semantics owners it makes: the node and the handlers it last told `true`. A move walks the new
node's ancestors through `SemanticsOwner::assistive_focus_chain`, tells the handlers no longer on
the chain `false` and then the new ones `true`, each once, after the pipeline borrow is
released. A node the owner no longer holds, or no owner at all, leaves every subtree, so each
`true` is followed by a `false`. Handlers are compared by `Rc` identity: `Semantics` keeps one
handler per mount, so a rebuild does not count as leaving. Deactivating the adapter moves the
cursor off the tree. No native adapter reports the cursor yet: the published `accesskit_ios` and
`accesskit_android` keep it to themselves, and every native adapter says `Unreported` ([Accessibility bridge fidelity](../../docs/gaps.md#accessibility-bridge-fidelity-properties-and-announcements)). The headless
test host reports it and moves it with `move_assistive_focus`.

**Why.** Input focus is the application's; the screen reader's cursor is the platform's and
moves without it, so it is never written into the tree. Keeping the told handlers on the
pipeline, not on the owner, means turning accessibility off and on still tells a subtree it was
left.

**Test.** `the_cursor_enters_and_leaves_subtrees`, `every_entered_subtree_hears_it_is_left`,
`a_panicking_handler_does_not_silence_the_others` in `tests/assistive_focus.rs`;
`the_assistive_cursor_entering_and_leaving_a_subtree_reaches_its_handler` and
`the_screen_reader_entering_the_carousel_pauses_autoplay` in `crates/flui-widgets/tests`;
`each_native_adapter_says_whether_it_reports_the_assistive_cursor` and
`the_assistive_cursor_reaches_the_listener_on_flui_s_tree_only` in `flui-native`.

### A text field's text is published as runs under pipeline identities

**Rule.** [ADR-0204](../../docs/adr/ADR-0204-synthetic-semantics-nodes.md). The render object that
lays out a field's text declares it as a `TextContent`: `TextRun`s, each one stretch of one line
in one direction of at most 256 AccessKit characters (`u8` byte lengths on `char` boundaries),
covering the value from its first byte, on lines that never go back, and a `TextRunSelection` in
`(run, character)` positions. `TextRun::try_new`, `TextBlock::try_new` and `TextContent::of_blocks` check that model. The
pipeline moves the runs' geometry into the window's space and gives each run a synthetic
identity, which it keeps through an edit
([ADR-0487](../../docs/adr/ADR-0487-a-text-run-keeps-its-identity-through-an-edit.md)): the runs are
matched with the ones the field had by a diff of their texts and the edited ones between them in
order, so only a run the edit added takes a new identity and only one it took away gives its own
back. The runs lie in blocks of whole lines (`TextBlock`), shared and never changed: a field of many lines
describes again the block an edit falls in, and the owner compares the runs of the blocks that are new or
have moved with the ones it published, and translates no run of another. A text field publishes its runs as
`TextRun` children after its own, linked
`next_on_line`/`previous_on_line` within a line, and its selection as `text_selection`; other
roles publish none. Content without identities, as when the identity space is exhausted, is
withheld whole, runs and selection together, and reported as `TextRunsWithheld`; the value
still reads. A platform `SetTextSelection` names run positions, so the owner decodes it
(`SemanticsOwner::semantics_action_request_for`, `PipelineOwner::decode_semantics_action`):
both ends must lie in the target field's current runs, else `ActionDecodeError::InvalidTextPosition`,
and the handler receives a `TextSelection` in bytes of the value. A request on a run goes to its
field. An agent reads the value, not the runs. `RenderEditable` builds the runs from
the lines its painter laid out, cutting a cluster longer than 255 bytes into pieces and a run at 256
characters, with the word starts the caret steps between (`text_boundaries::word_starts`);
`EditableText` takes a selection or a replacement through its keyboard edit path, on the source
behind its mask.

**Why.** AccessKit reads text only through `TextRun` children, and a `TextPosition` is a bare
node id: a reissued identity would point an old selection at other text, and one that ends with an
edit fails a reader whose next call is on its way. Separate types for run
positions and editor bytes make a mix-up a type error.

**Test.** `a_field_reads_by_character_word_and_line`,
`a_direction_change_inside_a_line_reads_as_one_line`,
`a_selection_is_read_only_from_the_fields_own_runs`,
`runs_without_identities_are_withheld_and_reported`,
`a_run_is_checked_against_accesskits_model`,
`an_edit_tells_of_the_runs_it_changed_and_of_the_ones_it_moved`,
`a_text_that_comes_back_is_told_whole` in `tests/text_runs.rs`;
`a_fields_runs_keep_their_identities_through_an_edit` in
`crates/flui-widgets/tests/semantics.rs`; for `EditableText`, `a_screen_reader_moves_by_word_where_the_caret_steps`,
`a_screen_reader_types_into_an_empty_field_and_selects_in_it`, `a_long_cluster_and_a_long_line_read_whole` and
`a_password_field_publishes_only_its_mask` in `crates/flui-widgets/tests/editable_text.rs`.

### A header publishes AccessKit's `Heading` at its level

**Rule.** `SemanticsRole::Heading` publishes `Role::Heading`, and its `HeadingLevel` (`H1`–`H6`,
one-based as `aria-level` is) is published as AccessKit's zero-based `level`. A heading with no
level publishes none, and a level on a node of another role is not published.

**Why.** AccessKit's `Header` is HTML's `<header>` landmark: `accesskit_windows` 0.35 reports it
as a UIA `Group` with the `banner` landmark type (`node.rs`), so a title published as one never
reached a screen reader's heading navigation. `Heading` is UIA's `Text` with the `heading` ARIA
role, VoiceOver's `AXHeading` and AT-SPI's `Heading`. The level is an enum rather than an
integer because the six levels are the ones every platform names and a zero or out-of-range
level is not a state to validate at run time.

**Limit.** Measured through UI Automation on an `H2`: `accesskit_windows`
0.35 reports `AriaRole` `heading` and UIA `Level` 2, but `AriaProperties` `level=1` (AccessKit's
zero-based value written raw) and `HeadingLevel` `HeadingLevel_None`. FLUI publishes AccessKit's
documented zero-based level rather than compensating for one adapter; a client reading
`AriaProperties` sees the level one lower until the adapter is fixed.

**Test.** `a_header_publishes_a_heading_at_its_level` in `accesskit_translation.rs`;
`the_title_announces_as_a_level_one_heading` in `crates/flui-material/tests/app_bar.rs` for
the mounted path; `every_interactive_role_reads_as_the_role_uia_reports` for the wire fold.

### Where a node sits in a set, a tree and a table

**Rule.** A node's place in a set (its position, and the size of the set it contains), in a tree
(its level), in a table (the table's shape, a cell's row, column and spans, a header's sort) and
a container's selection rule are one group, `Collection` (`src/collection.rs`). It merges per
field: two nodes that each declare the same one cannot be one node, and agreeing does not help.
Two lists of three rows are two sets whose positions each restart at zero, which one container
could not say, so equal sizes are not an identity; slivers a caller composes into one set keep
their own containers, each with the whole set's size and the positions it continues from. A
member still merges with its container.

**Position on the item, size on the container.** AccessKit reads `size_of_set` from the nearest
ancestor the consumer keeps (`size_of_set_from_container`), never from the item; a node can carry
both, a tree item holding a nested list. The consumer drops a `GenericContainer`, so a size on a
node with no declared role would be read by nobody: such a node publishes as a `List`, and is
held to what ARIA gives a list, so a table shape or a selection rule declared beside its size is
dropped as it would be on a declared one. A set whose
size is `SetSize::Unknown` publishes no size at all, and so does one too large for the adapters to
convert (past `i32::MAX`), which every reader therefore sees as unknown from the moment it is
stored, since AccessKit has no way to say "unknown"
and a number would claim the set ends where the built members do.

**A position counts from zero; a level, a row and a column from one.** A position is
zero-based as AccessKit's is (the adapters add one). A level, a row and a column are the numbers
ARIA's authors write, `1` for the first, and are `NonZero` types so that a zero-based first row
cannot be passed by mistake; the translation subtracts the one AccessKit does not have. Spans of
one are not published.

**Checked by role.** A level, a table's shape, a cell's position, a row's index, a sort and a
selection rule are authored, so the ARIA roles that support them are listed in
`applicability.rs`; a row takes an index of its own, not a cell's column and spans. Position and
size are not checked by role: the framework derives them, whatever role the node declares. The
assembly checks them against each other once the tree is built (see flui-rendering's
architecture): a position past its own known set's size is not published, and the totals of the
known sets above an unknown set, or above a member numbered for another set, are withheld
(ADR-0227), since the consumer would read "item 8 of 3" or "item 12 of 5". A lazy host's
`SemanticsCollection` and a `size_of_set` a caller declares are both sets to that check.
Anything past what the adapters convert to an `i32` (a position, a level, a count, a row, a
column, a span) is not published either.

**Reach.** `accesskit_windows` 0.35.3 reads the position and size, a level and a sort into UI
Automation (`PositionInSet`, `SizeOfSet`, `Level`, `AriaProperties`), and not a table's counts,
a cell's indexes and spans or a selection rule (upstream marks tables TODO). Those are published
and pinned through `accesskit_consumer`; a UI Automation fixture for them waits for the adapter.

**Test.** The collection rows of `every_published_attribute_reads_through_the_consumer` and
`an_inapplicable_attribute_is_not_published`, `a_member_reads_its_size_from_its_container`
in `src/accesskit_translation/coverage_matrix.rs`; `collection_places_conflict_one_by_one` in
`src/configuration.rs`; the lists, tables and trees of `collection_semantics` in
`crates/flui-widgets/tests`.

### 7. The in-process wire read projects the published AccessKit node; roles fold to what UIA reports

**Rule.** `SemanticsOwner::read_wire` (`src/agent.rs`) answers an agent with ADR-0080 wire
nodes projected from the tree the platform adapter is handed (built from
`to_accesskit_tree_update`, then kept up to date, below),
read through `accesskit_consumer`: `common_filter` without its clip rule decides which nodes
appear (a hidden node drops its subtree, a `GenericContainer` is lifted into its parent, a
focused node is kept), so an agent reads every built node, a row a scrollable keeps past its
viewport included, while a screen reader stops at the first row past each edge. A static text is named by its value, and the actions follow UI Automation's pattern predicates
(`is_invocable`; `Toggle` for a toggled node that is not a selection item; `SelectionItem` as
`accesskit_windows` 0.35 offers it). `set_value`, `expand`, `collapse`, `scroll_into_view`,
`focus` and `show_context_menu` are listed only when the node carries the AccessKit action that
performs them; `show_context_menu`, which no UI Automation pattern offers, is listed last. A
password field's value is never read. A selection item reads `selected` as `SelectionItem` does
(a radio button's is its toggled state), and any other node with a selected state reports it
too, as Flutter 3.50.1's `SemanticsFlag.isSelected` belongs to no role; the normalized outline
keeps only the first kind, which UI Automation can read. A heading reads its `level`, one-based
where AccessKit's is zero-based. `wire_role` folds each AccessKit role to the wire role
the desktop server reads for it on Windows: the control type `accesskit_windows` 0.35 gives it,
through the desktop server's control-type table, with its ARIA restorations (cells, rows,
headers, a switch, a heading) and its `IsPassword`/`IsDialog` refinements. `native_role` keeps the AccessKit
name. `resolve_wire_action` refuses an action the node does not advertise *now*, so `expand` on
an expanded node is `action_unsupported`.

**Why.** One derivation for both backends: the desktop server reads the same AccessKit node
through UI Automation, so a second derivation from FLUI's roles would drift from what the OS
reports. The fold targets UIA rather than AccessKit's full role set because the wire
vocabulary is the desktop server's, and ADR-0095 §4 compares the two backends after
normalization. The direction check reads the last committed tree, which lags the request as
the adapter's copy does; that lag matters only for a click-only expandable node (mapping
decision 5, Limit).

**Rows past a viewport.** Every agent operation that names elements (read, locate, wait, an
action's resolution, the MCP tools) uses that one filter, as `flutter_test`'s `find` sees built
rows past the viewport. Whether such a row is shown is the actionability `visible` check, which
alone reads `common_filter` with its clip rule and narrows the rect by every ancestor that clips
its children, so a tap on it fails with `not_actionable` (`visible`). Test: `tests/actionability.rs`
`a_reader_stops_past_a_scroll_views_edge_and_an_agent_reads_every_row`; `flui-testing`
`a_row_past_a_lists_viewport_is_found_and_a_tap_on_it_is_not_visible`.

**One tree per publication.** Every read runs over an `accesskit_consumer` tree, and building one
translates and copies each node of the window. The owner keeps the tree the last read built
(`agent::kept`) and applies each publication after it as the adapter does, so bringing it up to
date costs what the frame changed; a publication told whole (another root, a reconnect) builds it
again. A publication that changes the tree and finds no read since the one before drops it, and so
does the end of a lease on the window (`SemanticsOwner::release_agent_tree`): an idle window holds
the copy an attached agent read last until that agent leaves. While something waits for the next
flush, and where the tree cannot be published, the reads of that one state of the window share a
tree, or the finding that there is none, built for it. A message that waits to be announced is no
part of what an agent reads and builds nothing. The owner holds what is kept
behind a trait only a read implements (`agent::kept::Follows`), so a binary that serves no agent links
no `accesskit_consumer` for its publications (ADR-0402).

A search walks the kept tree once (`agent::outline`), so its time grows with the window, and
copies no node but its matches: a criterion reads the one field it compares (`WireFields`, the
derivation `wire_node` writes out). A parked wait is a `Watch`, which walks the tree once for each
state it is in (`stamped::Stamp`, ended by any mutable borrow of the tree, a frame's that assembles
an equal tree included) and decides any other turn from what it read last. A tree that cannot be
read (two nodes under one identity) shows a wait nothing, not even that an element is gone, until a
frame mends it. Tests:
`tests/agent_tree.rs`, `a_kept_tree_reads_as_one_built_anew`, `a_watch_follows_the_frames`,
`a_watch_reads_a_waiting_change_once`, `a_parked_wait_copies_the_nodes_a_frame_changed`,
`a_window_nobody_reads_drops_its_tree`, `the_waits_of_one_turn_share_a_tree_no_flush_delivered`,
`a_waiting_announcement_builds_no_tree`,
`a_tree_that_breaks_the_contract_is_malformed_until_a_frame_mends_it`; the `agent_read` bench times
a window of 9,981 nodes.

**Geometry and dialog roles.** The rectangles are
surface-relative physical pixels, reported as `surface_rect` with no screen `rect`: the UI runtime
knows no window position, and a client that reads `rect` as screen pixels must find none rather
than a misplaced one. `AlertDialog` and `Dialog` read as `dialog` (UIA's `Window` with `IsDialog`),
and a `Keyboard` key or `TabPanel` as `pane`, as the desktop server would report them.

**Test.** `src/agent/tests.rs`: `every_role_but_none_reads_as_a_wire_role`
(ADR-0095 "Mapping pinned"; `none` is the documented exception),
`every_interactive_role_reads_as_the_role_uia_reports`,
`wire_role_matches_the_windows_adapter_for_every_role_flui_publishes` (transcribed from the
adapter and desktop sources, and checked to cover every role FLUI publishes),
`the_role_fold_was_transcribed_from_the_locked_windows_adapter` (fails when `Cargo.lock` moves
`accesskit_windows` off the release the fold was transcribed from),
`generic_containers_are_lifted_and_hidden_subtrees_dropped`,
`advertised_actions_follow_the_uia_patterns`, `disclosure_requests_follow_the_expanded_state`,
`set_value_reaches_the_handler_with_its_payload`, `a_disabled_node_refuses_with_disabled`,
`read_honours_max_depth_and_max_nodes_and_says_truncated`,
`a_read_tree_round_trips_through_json`, `a_read_carries_the_heading_level_the_selection_and_the_context_menu`
and `a_changed_level_or_selection_is_a_change_of_state`. `every_wire_action_routes_to_a_semantics_action` pins
`semantics_action_for_wire` to the Windows adapter's route row by row, and `show_context_menu` and `command`, which
that adapter does not route, to AccessKit's `ShowContextMenu` and `CustomAction`.


### The coverage matrix reads every attribute back through `accesskit_consumer`

**Rule.** Each role and each attribute FLUI models is published on a node under a window root
and read back through `accesskit_consumer`, the tree model every adapter reads: the role passes
`common_filter` under its own AccessKit role and is named by its label, and each attribute
reaches the consumer as its AccessKit property (`coverage_matrix.rs`). An attribute or state
added to the model does not compile until the matrix gives it a row or the reason it is not
published (framework bookkeeping, or a property AccessKit does not have). The matrix
is pinned to the AccessKit releases it was read against: bumping `accesskit` or
`accesskit_consumer` fails until its rows are re-read, as bumping `accesskit_windows` does for
the wire fold.

**Why.** Comparing the fields translation wrote proves only that translation wrote them; a
property the consumer reads under another accessor, filters out or names differently passes
such a test and still never reaches a screen reader.

**Naming.** The consumer names a node from its own label, then from its `labelled_by` targets,
and a button, link, check box, radio or menu item with neither from its descendants' text (AccName
1.2's name from content, as `accesskit_consumer` implements it). The matrix pins the first and
the last; `a_labelled_by_target_names_its_source_through_the_consumer` the second.

**Set position.** The position is the item's and the size is its container's; the matrix pins
each, and `a_member_reads_its_size_from_its_container` reads the pair the way an adapter does
(see "Where a node sits in a set, a tree and a table").

**Test.** `every_published_attribute_reads_through_the_consumer`,
`every_role_is_kept_and_named_through_the_consumer`,
`a_control_without_a_label_is_named_by_its_content` and
`the_matrix_was_checked_against_the_locked_accesskit` in `src/accesskit_translation/coverage_matrix.rs`.

### An attribute the declared role does not support is not published

**Rule.** `applicability::applicable(role, attribute)` encodes WAI-ARIA 1.2's supported states
and properties per role for the role-dependent ones an author declares: checked or pressed,
selected, expanded, read-only, required, modal, the numeric range, the placeholder and a
heading's level. FLUI's text-input kinds read as `textbox`. One table, `FIELDS`, ties each of
them to the fields that hold it; translation reads `retain_applicable`'s view of a node (borrowed
when nothing is left out), and the owner's report and its action resolution read the same view, so
a state left out is neither published nor routes a request; the two cannot
disagree. Two cases are checked against the node as well as its role: a toggle's mixed state,
which ARIA forbids on a radio button, a switch and a radio menu item, and a separator's range,
which ARIA defines only for a focusable (interactive) separator. A row's or a header's expanded, read-only and required states, and a grid
cell's expanded state, depend on the table around it (a tree grid, a grid), which the role-only table cannot see, so they are left
out. A node with no declared role (`SemanticsRole::None`) is not checked: it names no ARIA
role whose table could reject anything. A set's position and size are not checked: the framework
derives them from the collection a node sits in, whatever role the node itself declares.

The owner queues what a publication left out, once per node and attribute within it, with what is
wrong with the tree as a whole: several nodes that claim focus, or a defect of its assembly for
which nothing is published (`TreeDefect`: a node reached twice, two rooted nodes under one
identity). It reports nothing itself: a flush runs inside the pipeline's checkout and the widgets
binding's lock, and a `tracing` subscriber is user code that may reach either. A read of such a tree
runs inside the checkout too, so it answers `Malformed` and logs nothing; the publication that met
the defect has queued it, once for as long as the defect lasts. An edit the tree refuses while it is
assembled (`RefusedEdit`: a child that is missing, has a parent or is above the node, a link or a
removal that meets a cycle) logs nothing either: the tree keeps the first few until the owner's next
report, and a custom action added without its label is reported by the publication of its node. After
each flush, and before it lets an owner go, the pipeline moves the queue onto itself, so neither
disabling semantics, nor replacing the owner, nor a publication that panicked drops it. Every frame
driver reports it once its locks are released (`PipelineCell::report_semantics_diagnostics`: the
runtime's frame, a failed one included, once layout availability reflects it;
the headless harness's frames): the findings move out under one
brief checkout, so a subscriber that replaces the owner cannot retire another's finding, and a
subscriber that panics puts back what it left unreported, its own finding included, ahead of
anything queued since. The runtime contains a reporting panic, so the frame's outcome or error
stays the one returned; the runtime also schedules another frame to retry the report.
A finding still queued and the same finding from a
newer change are two reports. `flui-testing`'s `HeadlessHost::pump` fails every frame in which an open window's publication
left anything out or first showed a defect of the tree (`a_bare_host_frame_fails_on_an_attribute_its_role_does_not_support`), from a record the pipeline keeps apart from the
report queue (`PipelineOwner::take_unchecked_semantics_diagnostics`, with the `testing` feature),
so a reporting subscriber cannot hide a finding and a widget's author error surfaces in its own
tests.

**Why.** ARIA 1.2 requires a user agent to ignore a non-global state or property on a role that
does not support it; publishing one anyway hands
each adapter a combination it handles differently. A widget declares a state where its role
carries it: a filter chip, a toggle button, publishes its selection as pressed; a list tile
marked selectable is an option (`ListBoxOption`) that always declares whether it is selected, so
its role never changes with selection, and any other tile declares no selection.

**Test.** `applicability_follows_aria`, `every_role_attribute_has_one_field_row` and
`the_view_drops_what_the_report_names`, `a_mixed_toggle_is_supported_only_where_aria_allows_it`
and `a_range_is_supported_on_a_separator_only_when_focusable` in `src/applicability.rs`;
`an_inapplicable_attribute_is_not_published` in `src/accesskit_translation/coverage_matrix.rs`;
`an_inapplicable_attribute_is_reported_once_per_change` and
`a_queued_diagnostic_and_a_newer_change_are_two_reports` and
`a_state_the_role_does_not_support_routes_no_action` in `owner.rs`;
`a_defect_of_the_tree_is_queued_by_its_publication_and_never_logged_by_it_or_a_read` and
`a_defect_that_lasts_is_queued_once_and_again_when_it_returns` and
`an_installed_callback_queues_what_its_first_publication_finds` and
`a_refused_edit_is_reported_with_the_diagnostics_and_never_logged` and
`a_custom_action_without_a_label_is_reported_by_its_nodes_publication` in `tests/tree_defects.rs`;
`a_subscriber_reads_the_window_while_a_tree_defect_is_reported` and
`a_retiring_semantics_owner_leaves_its_findings_to_the_pipeline` in
`crates/flui-rendering/tests/semantics_assembly.rs`;
`a_diagnostic_is_reported_outside_the_pipeline_checkout` in
`crates/flui-widgets/tests/semantics.rs`; `a_selectable_tile_is_an_option_whether_or_not_selected`
and `a_filter_chip_announces_its_selection_as_pressed` in `crates/flui-material/tests/`;
`a_frame_reports_its_semantics_diagnostics` and `a_panicking_semantics_report_schedules_its_retry` in
`crates/flui-runtime/src/ui_runtime/tests/frame_failure_containment.rs`;
`a_headless_frame_fails_on_an_attribute_its_role_does_not_support` in
`crates/flui-testing/tests/a11y_query.rs`.

### A role ARIA forbids a name carries its label as its description

**Rule.** WAI-ARIA 1.2 forbids a name on caption, code, deletion, emphasis, insertion, paragraph
and strong (`applicability::prohibits_name`). A node of one of those roles publishes no label;
its label becomes the description, ahead of the hint and joined to it by a newline. A node with no
role and a label still publishes as static text named by its value (mapping decision 4).

Relations follow the same rule. The nodes labelling such a node name it no more than its label
does: their text, joined by spaces, leads its description, since no shipped adapter reads
`described_by` (ADR-0205). A target's text is what an adapter names from it: a static text's
published value (label, then value), anything else's label, never a control's value (it names
nothing, and a password's would leave its node's protection). Conversely, an adapter names a node
from its labelling nodes' own names and finds none on such a role, so a node labelled by one is
named here, from every labelling node's text, unless it is named directly. The relation index
carries each target's text, so a caption that changes under a clean source republishes it.

**Why.** Dropping the label would lose the text for the user; publishing it as the name hands the
adapter a combination ARIA rules out ([Name From: prohibited](https://www.w3.org/TR/wai-aria-1.2/#namefromprohibited)
covers `aria-label` and `aria-labelledby` alike). The description keeps the text reachable.

**Test.** The `label of a role ARIA forbids a name` row of
`every_published_attribute_reads_through_the_consumer` and
`every_role_is_kept_and_named_through_the_consumer` in `src/accesskit_translation/coverage_matrix.rs`;
`a_labelled_by_target_names_its_source_through_the_consumer` in `tests/incremental_flush.rs`.

### Publication reads attributes in place

[ADR-0206](../../docs/adr/ADR-0206-typed-semantics-attributes.md): a configuration's
payload is one `SemanticsAttributes`, and publication reads it through a borrowed
`PublishView` (identity, effective actions, bounds, addressable children) rather than a
copied payload, so there is no second shape to keep in step with it; the platform's
cross-thread handoff is the AccessKit `TreeUpdate`. `SemanticsAttributes` is the crate's:
consumers read and write a node through `SemanticsConfiguration`'s accessors. A selection-only annotation still reaches the
platform (`a_selection_only_annotation_reaches_the_platform`).

### The identifier names the node its configuration forms or joins

**Rule.** [ADR-0240](../../docs/adr/ADR-0240-semantics-identifier.md)'s identifier is published as
AccessKit `author_id` and as the wire `Node.identifier`, and never as text. Setting it neither marks
the configuration annotated nor makes it a boundary, so a configuration with only an identifier
contributes nothing and names no node. `absorb` carries it, first wins
([ADR-0407](../../docs/adr/ADR-0407-an-annotation-names-the-control-it-holds.md)): a
configuration absorbed into an ancestor or a `MergeSemantics` names that node when the node has no
identifier of its own, and the receiver keeps its own when it has one. So a control that joins the
`Semantics` above it keeps its identifier on the node it joined, as Flutter's
`SemanticsConfiguration.absorb` does (flutter/flutter@3.50.1
`packages/flutter/lib/src/semantics/semantics.dart:6954`). A node publishes one identifier, so
outside a merge two different ones are two nodes: `can_absorb` and `can_join` refuse a
configuration whose identifier differs from the node's or a sibling's, and it forms a node of its
own that keeps its id (Flutter keeps the first and drops the other). A `MergeSemantics` takes
everything, its own identifier or the first merged one. A control's node that takes the `Semantics`
holding only it (`absorb_enclosing`) reads that annotation first, so its identifier wins there as
its label reads first. A node AccessKit's filter lifts into its
parent (no role, label or text, or the `Generic` or `Presentation` role) takes its identifier with
it, so no agent or OS automation locator selects it (the web mirror still writes `data-flui-id`).
`read_wire` lists a `TreeDiagnostic::UnpublishedIdentifier` for each identifier and node it is
lifted into, at most 4 nodes per identifier (a row template names its first rows) and 256 in all,
and the deprecated `flui_testing::tester::TestError::UnpublishedIdentifier` (the scenario
tester does not raise it yet) gives the form that is found (a role on
the node, or the identifier on the control). The kit raises it when a locator matches nothing and
names a lifted identifier: its own, or a scope's that no published node carries. It only explains
a failure, so `to_be_gone` still passes on a lifted identifier. Past the cap a
lookup falls back to `NotFound`.

**Why.** An identifier that annotated or split nodes would change the tree, and so what a screen
reader says, by adding a test id. One dropped on absorb would lose a control's id whenever the
control joins the annotation that names it; first wins keeps a node that names itself from taking
a descendant's id, and keeps a merged parent to one id.

**Test.** `the_identifier_is_exported_unannounced_no_boundary_and_joins_first_wins` in
`tests/identifier.rs`, `an_identifier_on_a_node_that_publishes_nothing_else_is_reported` and
`unpublished_identifiers_are_reported_once_per_parent_and_bounded`,
`an_identifier_lifted_under_many_parents_leaves_room_for_the_rest` there; the `identifier` row of
`every_published_attribute_reads_through_the_consumer`.

### Siblings sharing an identifier are reported, not repaired

**Rule.** An identifier is unique among its siblings (ADR-0240 §4), and nothing enforces it:
translation publishes every identifier as its author wrote it. Siblings are the children an
agent sees: `accesskit_consumer::common_filter`'s without its clip rule, where an unlabelled container's
children join its parent's. `read_wire` lists a `TreeDiagnostic::DuplicateIdentifier` for each
clash, naming the parent and the siblings in tree order, and checks the children of every node
it reaches, including those its budget leaves out. In debug builds, a publish that changes an
identifier checks the published tree and queues a `SemanticsDiagnostic::DuplicateIdentifier`
for each clash it has not reported in that shape; the frame driver logs it with no lock held,
like every owner diagnostic, and the testing kit fails a frame that leaves it unchecked. The
same identifier on nodes that are not siblings is no clash.

**Why.** Dropping or rewriting a duplicate would change what the author wrote, and a locator
matching the written value would then miss it; reporting the clash as data lets a test or agent
assert on it, where a log alone would not. Logging inside `flush` would run a subscriber, which
is user code, under the pipeline's borrows.

**Test.** `siblings_sharing_an_identifier_are_reported_and_published_as_written` and
`debug_builds_queue_a_published_clash_once_per_shape` in `tests/identifier.rs`.

### Locators and actionability are pure reads of the published tree

**Rule.** A `Locator` resolves over the filtered tree the adapters see, reading the same wire
`Node` as `window.snapshot`, so a locator matches what the outline shows. `within` and `has` are
scopes over that tree: an unlabelled container that is lifted away is no ancestor. A strict
locator lists every match in `locate_wire`, `max_matches` keeping the first and counting the rest;
where one element is needed, the list read with `max_matches` of `STRICT_CANDIDATES` goes to
`flui_protocol::locator::resolve_strict`, the one strict-locator rule, which counts every match and
names the first ten as outline lines. Actionability is two calls with the caller's hit-test between them:
`actionability_point` says where a pointer would land, `actionability_wire` takes the render
objects the hit-test found there, most specific first. A path maps to the first render object
that shows a node in the filtered tree: a region it authored that the point reaches (a link of a
paragraph, on its glyph boxes alone when it wraps, and nowhere for a run with no glyphs:
`SemanticsRegion::hit_rects`), else its own node, whose id is the render object's name (its `SlotName`, ADR-0565 §4). The regions of
the path's render objects are read from the tree the published read is translated from, by the
host each region node names.
`SemanticsOwner::revision` counts what an agent may read differently: it grows with each publication
that delivered something, and with one that delivered nothing where a click or a command takes other arguments
than before, which AccessKit has no word for (ADR-0526). Matches and
facts carry it.

**Why.** The hit-test is render-tree code and user code (a render object's hit test), so it must
not run under a semantics borrow; splitting the check keeps the owner free of callbacks. Naming
a render object's own node by its id means there is no index to go stale, and the regions are
found from their hosts in the same tree, so they cannot drift from it either; a handle's generation
makes an old handle detached after its slot is reused. `visible` leans on the clip the semantics
assembly already applies and adds only the window region: a second clip computation here would be
a second place to be wrong. A region reached only on its hit rects is visible where one of them
is shown, and the pointer is aimed at the first shown: `visible` never holds where no pointer
reaches.

**Test.** `locate.rs` and `actionability.rs` in `tests/`.

### A locator is derived by the outline it is searched in

**Rule.** `SemanticsOwner::derive_locator_wire` answers a locator that one element alone matches
([ADR-0497](../../docs/adr/ADR-0497-the-app-writes-a-locator-for-an-element-and-a-trace-holds-one-beside-the-handle-an-act-is-aimed-at.md)
§2). `agent::derive` lists the entries of `agent::outline` by each criterion a locator has, in tree
order, and reads them through the `WireFields` a search reads. A subtree is a range of that order, so
whether an element is the only one of its kind under an ancestor is a binary search, and the climb
ends at the first ancestor that holds another like it. Nothing the tree shows only for the focus
enters a locator (`needs_the_focus`).

**Why.** A second walk with a filter of its own would write locators a search does not resolve. What
enters a locator has to be there in another run, where the focus is elsewhere.

**Test.** `derive.rs` in `tests/`: the rules as a table, and generated trees whose every element is
found by its own locator and by no other. Debug builds resolve each answer before they give it. The
`agent_read` bench times a derivation beside a search.

### Accessibility rules read the published tree and name its elements

**Rule.** `SemanticsOwner::audit_unnamed`, `audit_target_size`, `audit_unreachable` and `audit_no_keyboard` walk the nodes an agent reads
(the agent filter, past a scroll view's edge included) and answer the protocol's `AuditFinding`s
with each element's `ElementRef`. An element is interactive when it advertises `invoke`,
`toggle`, `set_value`, `select`, `expand` or `collapse`, not `show_context_menu`, which a
`SelectionArea` offers on its text (`a_context_menu_region_is_no_target`); `unnamed` reports one whose wire name is
empty. `target_size` judges, against a `MinimumTarget` the caller passes, what a pointer reaches of
an element once every scrollable above it has revealed as much of it as it can. Which clip moves with
a scroll position is known where the clips are, so the caller answers that size
(`PipelineOwner::revealed_size` in `flui-rendering`) for the element's whole bounds
(`window_reveal_rect`). The slider that stands for a scroll view's position (role `slider`, publishing
a scroll, or the child of a scroll view, for one that loops has no end to publish) is no target: it covers the view, and a pointer in it reaches the content, so it is neither
judged nor what a missed target lands on. An element that neither the window nor its popup shows now
is not judged, nor is a `link` beside a named sibling that operates nothing (a link inline in the
regions a paragraph publishes), nor a target inside an interactive ancestor of which a pointer
reaches the minimum. A target a fixed clip cuts is judged by what the clip leaves, and its finding
names the bounds it was cut from. An element laid out with no size, or wholly outside the window, or the page of its popup, with no
node above it there that publishes a scroll, is `unreachable`; a scrollable itself never is (a closed
panel), nor is one a clip hides whole, which is published hidden and no agent reads.
An enabled element that takes no focus is `no_keyboard`, unless it publishes the keys that do the same, as a modal
barrier names Escape, or a node above it publishes a menu and the key that opens it, as a selection toolbar does. A
tab, an option or a check box with no handler is not judged.
`same_name` and `covered` (`audit/crowding.rs`) compare controls with each other: by what is read of them, and
by the room the ones over a control leave of it. Which of two is over the other the tree does not say where
neither holds the other, so the caller answers it by a hit test.
`no_alternative` (`audit_no_alternative`, ADR-0596) judges claims its caller reads from the detectors: an element, the
gestures taken on it, and whether the detector holds it. The way from the element to the root answers each kind of
gesture by the kinds of action it meets, up to a scroll view, a dialog or a popup, past which only a scroll answers.

**Why.** WCAG 2.5.8 exempts a target set in a sentence or held to the line-height of the text
around it, which is what a paragraph's link region is: no change to the link fixes a height the
line sets. A pointer that misses a small target inside a larger interactive ancestor lands on
that ancestor, which Android's Accessibility Test Framework demotes to a warning; an
`AuditFinding` has no severity to say so ([gaps](../../docs/gaps.md#accepted-adr-sections-not-built-yet)),
so the case is not judged rather than reported as a defect. The framework's two other exemptions
are built above or kept: the scrollable edge is the
revealed extent, and a target clipped by an ancestor, which the framework also reports as a
warning naming the unclipped size, stays a finding naming its bounds, because only the part shown
can be reached. WCAG's spacing exception (an undersized target whose 24 px circle meets no other
target) applies to its 24 px minimum alone and is not built.

The rules live with the tree they read (ADR-0400 §5); the development agent's
`audit.screen` is their caller. Scrolling reveals the rest of a row a viewport cuts, so the part it
shows now says nothing about the target's size: judging it is the defect Flutter's tracker
records for `MinimumTapTargetGuideline`, which fails a row partly scrolled under a pinned app bar
(flutter/flutter#144121). A clip that never moves (a clip rect, the window's edge) leaves a
sliver for good, so that sliver is judged. The published bounds answer neither: the assembly has
narrowed them to what shows, by every clip. Nor is this the region `visible` reads
(`shown_bounds`, cut by the window or by the page of the popup a node stands in): a pointer cannot reach
what a viewport hides now. The minimum belongs to the
presentation's gesture settings in `flui-interaction`, a crate above this one, so it is a
parameter, finite and positive by construction, and the caller picks the pointer it judges for:
the agent the platform's primary pointer, the testing kit's gesture-alternatives check a finger
(its own minimum, judged by the same `MinimumTarget::admits`). `admits` refuses a non-finite
extent, and meets the minimum to within half a hundredth of a logical pixel: a published extent
is scaled to device pixels and back, and at a ratio that is not a power of two (1.1, 1.3, 1.4)
the round trip leaves a target laid out at exactly the minimum a few ulps under it. The
tolerance is far above that round-off and a fiftieth of the smallest device pixel a platform
draws, and a target that fails prints, at a finding's two decimals, under its minimum.

**Test.** `audit.rs` in `tests/`; over real scroll views, `a_target_is_judged_by_the_size_scrolling_gives_it`
(`crates/flui-testing/tests/screen_audit.rs`).

## Numeric and directional input

ADR-0124 distinguishes expand/collapse from activation and numeric setters from
text edits (mapping decision 5). `NumericRange` admits only finite inclusive
values and positive finite steps, and `set_numeric_range` marks the node as a
slider. Whole-request platform translation preserves numeric payloads, and
`SemanticsOwner::resolve_action` refuses a numeric setter whose value is
missing, non-finite or outside the node's current range
(`numeric_setters_are_checked_against_the_current_range`), or outside the range
the last delivered update showed (mapping decisions, "Action resolution admits
what the current tree serves and the delivered update offered").
