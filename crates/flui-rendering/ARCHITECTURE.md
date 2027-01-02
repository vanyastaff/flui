# flui-rendering Architecture

This document is the per-crate architecture record for `flui-rendering`. It records the module map for this crate, the design decisions taken so far, the current thread-safety surface, the known friction not yet refactored, and the planned cleanups still to pick up.

Deeper write-ups for layout and hit-testing, and the render test harness guide, live alongside this file under [`docs/`](docs/).

Viewport offsets own position and detached layout proposals. Descendant reveal
is authorized through registered semantics ancestry, independently of cache
residency; offsets expose no unused implicit-scrolling policy flag
([ADR-0225](../../docs/adr/ADR-0225-viewport-reveal-authority.md)).

---

## Module map

| Area | FLUI module | Notes |
|---|---|---|
| Render object storage and state | [`src/storage/entry.rs`](src/storage/entry.rs), [`src/storage/state.rs`](src/storage/state.rs), [`src/storage/flags.rs`](src/storage/flags.rs), [`src/traits/render_object.rs`](src/traits/render_object.rs) | The render-object base is split: trait surface in `traits/render_object.rs`, owned storage in `storage/entry.rs`, mutable per-frame state in `storage/state.rs`, `Cell<RenderFlags>` flags in `storage/flags.rs`. Parent linkage is in [`src/storage/links.rs`](src/storage/links.rs). |
| Pipeline | [`src/pipeline/owner.rs`](src/pipeline/owner.rs) | `PipelineOwner` holds the root node and dirty lists. Single-threaded phase serialisation: `run_layout` / `run_paint` / `run_semantics`, each a method of the matching `FramePass<Phase>` only, a pass that borrows the owner for one phase (ADR-0399). `PipelineOwner::is_laying_out` / `is_painting` are a debug-build cross-check; the type system is the load-bearing enforcement. |
| Box protocol | [`src/protocol/box_protocol.rs`](src/protocol/box_protocol.rs), [`src/parent_data/box_parent_data.rs`](src/parent_data/box_parent_data.rs) | `BoxConstraints`, `BoxParentData`, `Size`-based geometry. |
| Sliver protocol | [`src/protocol/sliver_protocol.rs`](src/protocol/sliver_protocol.rs), [`src/parent_data/sliver_parent_data.rs`](src/parent_data/sliver_parent_data.rs) | Sliver protocol for scrollable layout. |
| Child storage | [`src/storage/links.rs`](src/storage/links.rs) | Single-child + variable-children storage; the parent stores `Vec<RenderId>`. |
| Render objects written as a configuration | [`src/layout.rs`](src/layout.rs), [`src/layout/`](src/layout/) | `Render`, the derived `RenderConfig`, `Hooks` and `Mounted`, the node the tree holds. The kinds of children built are `Through`, with `Through<Kept>` for a sliver, and `One` and `Many`, whose layout is one `BoxLayout` body ([ADR-0521](../../docs/adr/ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)). |
| Concrete render objects | [`flui-objects`](../flui-objects/src/) crate | `Padding`, `Center`, `ColoredBox`, `Flex`, `Opacity`, `SizedBox`, `Transform`, …; this crate keeps only the protocol/pipeline machinery. |
| Compositing layers | `flui-layer` crate | A sibling crate per the layered DAG ([`docs/architecture.md`](../../docs/architecture.md)). |

Cross-axis sliver tracks use dedicated typed
parent data for content versus positively weighted flex allocation, while
positions remain canonical render-tree state
([ADR-0228](../../docs/adr/ADR-0228-cross-axis-sliver-tracks.md)).

Authored accessible regions cross the render/semantics boundary through the
normal box/sliver adapters ([ADR-0223](../../docs/adr/ADR-0223-authored-semantics-regions.md)).
The pipeline retains their presentation-local identity authority across semantics
owner replacement. A pass walks what changed (ADR-0483 §2), validates key scopes and
reserves complete identity batches before mutating the current arena.
`harness_custom_paint_region_failure_keeps_all_anchors_and_retries` observes
mutation-free refusal and retry through `PipelineOwner::run_frame`.
Rejected drafts release topology buffers and retain opaque configuration
ownership under ADR-0127 while preserving the primary validation error.
Raw action ownership is pinned before folding, including blocked/custom actions
and temporary ancestor descriptions, and survives a second walk (ADR-0483 §5).
This prevents an overwritten receiver or omitted contributor from destroying
captures before the complete pass verdict. Healthy temporary pins retire after
publication and phase completion; no second geometry/topology cache is created.
`harness_rejected_semantics_drafts_preserve_the_error_and_destroy_the_callbacks`
checks forced merge, overwritten receiver callbacks, single and competing
destructor risks, unchanged publication and retry.

Render-subtree relocation is deliberately narrow: only an owner no `FramePass` borrows can detach, attach, or release a
batch. Detach returns an opaque, non-cloneable `DetachedRenderSubtrees` token
bound to the originating owner by private `Rc` identity. Reattach and
finalization release consume that token, returning it inside a typed failure
after mutation-free preflight when owner, epoch, live-node, or topology checks
fail. Finalization release does not delete nodes; it authorizes the existing
deepest-first element unmount so view lifecycle hooks remain canonical.
Fresh attachment reenrolls every repaint boundary in the batch, including
nested retained boundaries. A root-only invalidation could replay a stale
capture over a painter updated while detached; old paint flags cannot stand
in for a queue entry from the new attachment interval.
Every relayout boundary that still needs layout is marked again for the same reason: a box between
it and the batch root that takes the constraints it had is served, so the root's own layout does
not reach it.
`isolated_keyed_indicator_moves_between_configured_permissions_without_restarting`
in flui-widgets exercises relocation, pause and resumed visible motion through
the public widget composition.

---

## Mapping decisions

### Transform ancestry storage belongs to the presentation

`PipelineOwner::transform_to` borrows a reusable path buffer from its owner,
then releases the cache borrow before applying authored paint transforms.
Composition remains outermost-first. Read-only reentrant queries can take
separate buffers; RAII returns storage on refusal and unwinding. The pool moves
through pipeline phase transitions with the owner. The process-isolated public
test `committed_transform_queries_reuse_ancestry_storage` counts zero allocation
requests for warmed valid and invalid ancestry queries at depths 1, 12 and 100,
including a phase transition. `tests/hit_test_pipeline.rs` retains coordinate behavior.

### Sibling barriers travel through transparent wrappers

A subtree returns semantic fragments together with a preceding-sibling barrier.
Assembly clears earlier contributions in presentation order before applying
the reading ranks. Transparent wrappers forward the barrier; a formed boundary
consumes its descendant barriers and forwards only its own directive. Filtered
callback captures remain in the assembly operation's existing custody until the
phase ends. A subtree whose barrier is not what it was is assembled together with
its siblings. `a_semantics_barrier_crosses_proxies_but_stops_at_its_boundary`
checks published content, updates and stale platform action refusal through real
widgets. See ADR-0226.

### Siblings stand by their reading rank, then as declared

The walk puts what the children of a node contribute in the order of `RenderObject::reading_rank`,
lowest first, and equal ranks by slot, after the barriers are resolved and before it merges labels or
forms explicit children (ADR-0575). The rank compares the
direct children of one parent, so a wrapper that forms no node cannot pass it on. A kept subtree
stands only while its rank is the recorded one. `PipelineOwner::reading_place` walks up over the same
ranks and slots, with semantics on or off, for Tab. The widget consumer
`reading_ranks_reorder_published_siblings_after_local_updates` and `tests/reading_rank.rs` pin both.

### A wrapper of one passed-through child is its configuration

A type whose child is laid out in its own constraints at its origin is a struct of configuration
with `Children = Through` (`src/layout/`, ADR-0521 §1, §3, §6), not a `RenderBox` or a `RenderSliver`
of its own. `Mounted<T>` implements `RenderObject` for both protocols, so it serves a box tree and a
sliver tree from one declaration and has no forwarding to leave out. `T::HOOKS` adds what the type
does beyond that. A hook answers both trees alike. A sliver is hit in its hit test extent and has
no shape or area of its own, so a type with `hit_shape`, `hit_self`, `hit_area` or
`asks_child_outside_size` does not compile in a sliver tree. What follows from another answer has no
hook: a node is a barrier to expanded hit areas when its `hit` takes the position without asking the
child, and a box finds its hits inside its size unless it has a `hit_area` or asks its child outside
it.

What an entry of a hit path carries is one value, `Targets`, that `RenderObject::targets` answers for
a wrapper and for every other object. Both walks build the entry from it (`Targets::into_entry`), so
a new kind of target is a field and not a method on three traits.

A node whose configuration names a `SubtreeAnchor` (the hook `identity`) is named there from its
insertion to its removal. `Mounted` keeps the handle of the node, so an update that brings another
anchor moves the
name with nothing marked, and one that keeps the slot leaves it to a node that took it since.

A field of `Watched` sources holds its subscriptions itself, and `Mounted` ends them at the removal
of the node. The derive writes one line for both ways the field changes: another source, and a change
the source tells of. An update hands the subscription of a source that stays over to the next
configuration, so the ones left out end when the caller drops what was replaced, after the borrow of
the tree. A field that is a configuration itself (`#[affects(part)]`) is updated and listened to through
the same two methods, for the node of the whole.
`Watched` has no `PartialEq` on purpose: a field that hides one behind an alias would not be
listened to, and does not compile instead (`a_watched_source_is_seen_by_the_derive`).

A clip hook answers one `PaintClip`, and `Mounted` cuts the picture, the hits and the semantics
by it (`PaintClip::contains`, `PaintClip::approximate_bounds`), so a type cannot cut one of them and
leave another. The path a function of the application gives is kept beside that function in the owner
lane of `flui-interaction`: a paint asks for it (`resolve_path_clip`), and a hit reads what the paint
drew (`read_path_clip`). A function put in the place of another starts with no path. The semantics are cut
at the bounds alone, and those of a path that a function gives are taken as the whole box.

`RenderObject::draws_itself` answers whether a node paints more than its child: a wrapper says so by
its `paint` hook, and every other object by the default. `RenderNode` leaves out the opacity and the
filter of a node that has neither a child nor content, since a filter or a blend mode over nothing
changes the empty pixels up to the clip (`an_effect_with_nothing_under_it_is_no_layer`).

There are three clip hooks, of which a type has one, the last:
`clip`, a layer; `clip_in_paint`, a part of the node's picture; and `clip_child`, for a box whose own
paint reaches past the clip of its child, as a shadow does, and which opens that clip in its `paint`. A
shape that holds nothing shows nothing and is not hit.

**A sliver that is cut keeps its layout.** `Through<Kept>` stores the constraints and the geometry of the
last layout the walk accepted, for `LaidOutNode::laid`; it serves a sliver tree alone, and there alone may a
sliver have `clip` or `clip_in_paint`. The record is emptied as a layout begins, and while it is empty the
node is neither painted, hit nor published. A hit position becomes one in the coordinates the sliver
paints in by `constraints::SliverFrame`, the one copy of that rule.

The configuration is reached for writing by `Mounted::update` alone. It answers the impact from the
fields that differ and leaves what they replaced in its argument; the element of a
`flui_view::ConfiguredView` drops that after the object is back in the tree and the impact applied,
since a `Drop` is user code. `tests/configured_objects.rs` holds the update and the node of both
trees, `a_replaced_configuration_drops_after_the_update_is_applied` in `flui-view` the order.

### A box of one child writes its layout once

A box that gives its child another room than its own, or another place, has `Children =
One<BoxProtocol>` and one body, `BoxLayout::layout(&self, Room, Option<Kid>, &mut LayoutContext)` (ADR-0521 §1, §2). The
walk runs it to lay the box out, and with another `Walk` behind the child to answer an intrinsic size,
a dry layout and a dry baseline. A question is a `Room` whose upper limit along an axis is
`Limit::Content`, which `Room::limit` answers apart from no limit at all, so a body cannot take a
question for an infinite width.

- **A child is a token.** `Kid::layout` takes it and gives a `Laid`, which alone has a size;
  `Laid::place` takes that. The walk hides every child before the body runs and shows it when it is
  placed, so one dropped at either step is not painted, hit, described or read for a baseline
  (`a_child_that_is_not_placed_is_hidden`). The generation of the layout that hid it is stamped on the
  child too, since a child no layout has placed is otherwise taken for a shown one.
- **A question leaves nothing.** The body has `&self` and a `LayoutContext` whose draft a question throws away, so a run
  has nothing to undo (`a_question_answers_what_the_layout_does_and_leaves_nothing`,
  `a_question_leaves_no_draft`).
- **A box's own limits stay with it.** `Room::within` records them on an axis that asks, `clamp` obeys
  them, and `Kid::layout` drops them before the child sees its room.
- **Between the two forms** an old parent asks a configuration through the old queries. A
  configuration asks an old child its intrinsic size along the axis asked and its dry layout across
  that; it does not ask at all across a room that leaves no choice, which a child without a dry layout
  could not answer.
- **Where the child lies is kept where a hook reads it.** `One<BoxProtocol, Kept>` stores the rectangle
  the body placed the child in, once a pass, when it has ended with a size the walk accepts and with no
  stand-in for a failed descendant below; from its beginning until then `LaidOutNode::is_sound` is `false` and
  `LaidOutNode::overflows` is `true`, so a box that cuts what leaves it cuts. No other box pays for it.
- **One matrix shows a child elsewhere.** The hook `present` answers it over the place of the child, for
  the picture, the hits and the coordinates at once (`tests/presented_child.rs`). A plain move is a child
  offset without a layer, anything else the transform of the node's effects, inside its `clip`.
- **Several children come once each, in their order.** `Many<BoxProtocol, D, K>` lends a body the iterator
  `Kids`. They are painted in that order and hit in the reverse of it, whatever order the body places
  them in; one it drops is hidden, and one the hook `only_drawn` names is painted and nothing else.
  `Kid::data` copies what the box is told of a child; the node keeps of them, with `Kept`, one bit:
  whether it holds each child it shows.
- **The line of several children is read where it is asked for**: the highest (`Line::Highest`,
  `LineOwner::HighestChild`), the first (`Line::Child`) or the one in a slot (`Line::Of`), of the children
  the box shows. The box reads none in its layout, so
  its children stay relayout boundaries for it and a move of a line reaches the reader above alone.
- **Children that lie one after another, or in runs, are searched** (`Hooks::in_sequence`, `Hooks::in_runs`,
  ADR-0440), and nothing is stored for it: a hit test asks the
  child under the position alone.
- **A clip that never leaves is recorded in the picture** (`Hooks::clip_in_paint`). A layer's clip may
  change without a paint, so a measure out of view cannot rely on it and draws what is inside.
- **A child that decides no size is not asked.** `Kid::overlay` lays it over the box: a question about the
  size does not reach it, one about its line does.

### What a layout remembers or asks for is a draft, handed over once a frame

A body may run twice in a frame, or be thrown away with a question, so it neither writes what the node
remembers nor starts a motion. It leaves a draft: the memory it would have next (`LayoutContext::remember`,
`#[remembers(M)]` on the configuration) and at most one proposal to somebody outside (`LayoutContext::propose`,
`Decides`). The node keeps the last one (ADR-0521 §5, §7).

- **`run_frame` hands the drafts over** after the last layout and before paint, `PipelineCell::run_frame`
  with the owner back in its cell around each call, since the one who decides runs user code. A frame
  started from there is refused by a panic. Phases driven by hand (`FramePass`) hand nothing over.
- **`Verdict::Again` and a panic keep the memory** and lay the node out in the next frame; `Taken` adopts
  the memory of the same run. A node asks for itself in at most eight frames in a row in which nothing
  else in the tree asked for a layout: the bound is there to let the host sleep. A build between two
  layout passes answers the first of them and is not something else (`PipelineCell::answering_layout`).
- **`remember_settled` promises** that the body answers the room it has the same from the new memory, and
  costs no second layout. A node whose answer to a question is in use is laid out again even so, since
  that may have been about another room.
- **The draft of a node that waits for a layout, or that an ancestor does not place, waits on it.** An
  update of the configuration drops it and marks a layout, so none reaches a replaced listener.

`tests/drafts.rs` holds each of these; `RenderAnimatedSize` is the first user.

### A baseline taken from a child uses committed layout edges

The driver follows `RenderObject::line_owner` from box to box, adds each child's vertical layout offset
and bounds the walk by its arena's node count. A wrapper need not mirror child baselines or
truncate valid nesting at a fixed depth. Paint effects do not alter layout
baselines. A layout's read that crosses a relayout boundary records, in the
owner's `BaselineReads`, the box asked and the line it answered. After the roots of
a layout batch the pipeline reads the line again, once, for each recorded box whose line may be
that of one of them, and marks the parent of each box whose line moved,
or was read over a `LayoutBuilder` that had not run,
so the boundary stops a mark only from readers whose line held
(`baseline_reads::a_baseline_moved_below_a_relayout_boundary_moves_its_reader`).
[ADR-0433](../../docs/adr/ADR-0433-a-live-baseline-read-is-a-layout-dependency-of-its-reader.md)
records the contract and its distinction from multi-child baseline selection.
The objects harness rows
`harness_single_child_layouts_preserve_live_and_dry_baselines` and
`harness_deep_proxy_nesting_preserves_live_baselines` exercise actual parent
alignment and hypothetical queries through the public pipeline.

### UI subscriptions retain invalidation independently of external pressure

Render attachment hooks receive `LocalRenderInvalidationHandle`; worker
producers retain the bounded `RenderInvalidationHandle`. Local marks coalesce
by attachment and phase before waking and replay through canonical dirty walks.
Detach withdraws pending metadata before user cleanup. See
[ADR-0190](../../docs/adr/ADR-0190-owner-local-render-invalidation.md).
Runtime preparation drains accepted local, external and font invalidations
through `drain_pending_dirty_with_recovery`, borrowing the presentation's
existing custody rather than resuming a payload into a blanket preparation
catch. Canonical dirty admission has no user callout; an unproved walk is
`Unknown`. A visual-update callout after that admission is `Delivery` and a
failed wake leaves the accepted mark live. Stale-request diagnostics have no
such commit proof and remain `Unknown`. The standalone drain finishes its own
first-failure boundary after attempting the accepted tail.
In `tests/attach_detach_lifecycle.rs`,
`local_marks_survive_a_failed_wake_and_coalesce` and
`local_marks_wait_for_a_hook_and_end_with_the_attachment` pin wake recovery,
coalescing, removal and owner release.
`owner_release_withdraws_peer_handles_before_user_drop` checks that all peer
admission ends before user destructors, including owner release from a wake.
`subtree_cleanup_withdraws_all_selected_handles_before_user_code` pins batch-wide
withdrawal before parent-data cleanup, membership wakes and render detach hooks.
Removal and relocation close every selected interval first; detaching nodes
cannot reattach until their lifecycle hook runs. Unselected nodes stay attached,
and relocation later reopens fresh intervals.

### Semantics geometry follows committed paint transforms

The semantics walk composes parent edges from the root
through `RenderTree::child_step`, including the committed child
offset and the transform a sliver placed the child under. The resulting
root transform projects node bounds, unclipped reveal
geometry and parent clips. Recomputing only layout offsets leaves animation
bounds behind the painted child.

Projected corners and the resulting dimensions must remain finite. An
unrepresentable node bound is omitted while its children are still visited;
an unrepresentable clip refuses coverage. Later finite geometry can publish
again. Authored zero-size nodes retain the existing empty-bound behavior.

`animated_slide_publishes_bounds_at_its_current_sample` observes public
AccessKit bounds through running LTR/RTL transitions, including one beneath
translated and scaled ancestors. `animated_scale_and_rotation_publish_clipped_bounds`
checks centered scale/rotation with clips under a scaled ancestor.
`unrepresentable_projected_bounds_are_withdrawn_and_recover` checks overflow and
recovery. Restoring the offset-only assembler makes all three rows fail.

### Incomplete presentation geometry is unavailable

`PipelineCell` carries layout publication readiness independently of its owner
checkout. A runtime segment failure withdraws it before diagnostics and deferred
document grants; a completed replacement publishes it again. Geometry readers
use `try_with_layout`, so releasing a checkout cannot expose partially changed
render nodes. Document editing remains independent. `flui-runtime`'s
`parked_partial_text_geometry_is_unavailable_to_the_real_ime_store`
(`tests/contracts/text_frame.rs`) exercises a real
focused editable, later sibling failure, deferred edit and replacement layout
([ADR-0183](../../docs/adr/ADR-0183-explicit-numeric-text-sizing.md)).

### A presentation's ratio has one store

`PipelineOwner`, its `PipelineCell` and the presentation's registry driver share one
`Rc<Cell<DevicePixelRatio>>`. `PipelineCell::device_pixel_ratio` reads it without
borrowing the owner, so a reader inside a frame sees the presentation's ratio;
`PipelineOwner::set_device_pixel_ratio` writes it and republishes semantics, and
the runtime hands the store to the driver through the doc-hidden
`PipelineCell::shared_device_pixel_ratio`, so a spring resting on a length reads
every write. An owner replaced through `PipelineCell::with_mut` takes the cell's
store at its current value, as it takes the cell's leader watches.
`a_replaced_owner_keeps_the_cells_ratio` holds the cell, the replacement, its
semantics and the shared store together
([ADR-0415](../../docs/adr/ADR-0415-motion-rests-within-half-a-device-pixel.md)).

### Scroll notification failure cannot starve render invalidation

`ScrollPosition` delivers an accepted pixel change to widget and viewport
listeners under the same `PanicRecovery`. Both channels use the foundation
notifier's snapshot, live membership and separate capture retirement. Viewport
pointer identity is weak metadata paired with a listener ID; it does not add
another owner of a callback capture. Removal withdraws that identity before
retiring the callback outside the position borrow. After the healthy tails
finish, the first failure propagates (ADR-0178).

The public widget row
`show_on_screen_failure_continues_live_ancestors_and_fresh_requests_recover`
checks render notification after a value failure, live ancestor reveal and a
fresh request after recovery.

Framework command operations run pixel publication through the position's
`ScrollOffsetWriter`, with both notification channels, inside their
RecoveryScope. They do not start an independent healthy
receipt after an earlier command-retirement failure. The mounted widget row
`replacing_pending_scroll_motion_delivers_and_recovers_after_user_failure`
checks inherited custody with a self-removing observer's actual destructor.

### Ordinary text rejection remains a layout error

Typed and erased child layout, intrinsic, dry-layout and baseline queries
propagate `RenderResult`; an ordinary text failure supplies no stand-in geometry
and does not poison the node. The failing dirty root and unprocessed batch remain
queued until changed input resumes them. Independent successful relayouts are not
rolled back. `tests/text_context.rs` (`zero_text_scale_recovers`,
`rejected_viewport_text_preserves_metrics`,
`independent_viewport_resize_survives_text_failure`, and their siblings) pins
queries, repeated errors, viewport metrics, page resize mapping and recovery in
the same mounted tree. [ADR-0181](../../docs/adr/ADR-0181-fallible-text-and-layout-measurement.md)
records the cross-crate contract.

Viewport corrections are detached `ViewportLayout` proposals. A regular
viewport accepts native constraint-derived page mapping before measurement;
content-derived extents and shrink-wrapped dimensions are published only after
the proposal succeeds. `ScrollPosition` refuses a proposal if accepted input
changed during measurement. That ordinary refusal retains runnable layout work,
whereas unchanged rejected text waits for new input. The correction, reentrant
input and independent pending-boundary tests in
`tests/text_context.rs` pin publication
and recovery through mounted viewports.

The `trybuild_ui` test in `tests/compile_fail.rs` pins pipeline constructor
admission and phase boundaries: E0061 for construction without a text context,
E0277 for `Default` construction and downstream phase implementations, and
E0599 for painting from idle/layout or running a frame from layout. A passing
caller runs the complete phase sequence and returns to idle for `run_frame`.

This section records design decisions and why they were taken. Each entry follows the "Accepted trade-offs" format: state the rule (or absence of rule), the choice, the alternatives considered, the trade-off accepted.

### Scroll caches preserve materialized descendant reveal

[`SemanticsClip`](src/traits/render_object.rs) distinguishes authored bounds from
viewport cache geometry. Cache clipping cannot remove a materialized descendant
under a registered reveal ancestor. Explicit bounds and authored occlusion keep
their exclusion behavior; viewport paint clipping alone does not make a reveal
target hidden in the native accessibility tree. Content past a viewport is off
screen all the same, as Flutter marks it `isHidden`: a formed node publishes
`clips_children`, AccessKit's form of that flag, when each of its children has
an area, what the paint clips leave of them lies inside its rect, everything
shown below each child, merged content included, lies inside the rect of the
node above it, one child at least is shown, and a child is past the clip or the clip itself inside the rect.
AccessKit's filter then leaves a child wholly outside the node out of
navigation, except the first one past each edge, which a reader moves to in
order to reveal it; nothing it leaves out is shown, however the filter flattens
the tree, and the agent's `visible` check narrows by every such ancestor. The
clip may reach past the rect, as that of a list below a header or inside padding
does, and stand below the node, as that of a scroll view does. A subtree whose
containment changed, or of which the clips began to leave something or nothing,
is assembled together with the nodes above it. The clip a node lies under is
paint's own clip, less the room a pinned header takes: `describe_approximate_paint_clip`
reports none where paint clips nothing, as a viewport whose content fits it does,
and a viewport narrows it by a pinned header's room, as Flutter's viewport does,
so a row wholly behind a translucent pinned header counts as past the edge. An empty child
keeps the flag off ([gaps](../../docs/gaps.md#an-empty-cell-keeps-the-rows-past-a-tables-edge-within-a-screen-readers-reach)); the root never publishes it. Assembly retains both clipped
publication geometry and unclipped reveal geometry, both in the node's own space, paired with
the ancestor's published scroll position. Callback snapshots leave the owner
borrow before invocation or retirement; delivery belongs to `SemanticsOwner`.

[ADR-0168](../../docs/adr/ADR-0168-descendant-reveal-through-scroll-ancestors.md)
records the cross-crate contract. Existing public row
`a_semantics_clip_drops_a_child_that_falls_entirely_outside_it` preserves explicit
bounds, while widget row
`show_on_screen_reveals_offscreen_targets_on_both_axes_and_reverse` exercises
actual viewport addressability, advertised native actions and visible output;
`a_reader_reaches_the_row_past_a_lists_edge_and_scrolls_it_in` pins the filter
and the reveal of the row past the edge.

### Render storage and pipeline callbacks drop as std drops

Dropping a render entry drops its render object, then its parent data; a
render tree drops its entries in slot order, and a `VisualUpdateNotifier` its
reference to the visual-update callback. If one of
those destructors panics the rest are still dropped and the first panic
propagates; one that panics while the thread is already unwinding aborts, as
in std (ADR-0281, which supersedes ADR-0127). Framework-owned entry state
(geometry, links, layout cache) drops normally. Semantic `dispose` is not
invoked by physical destruction. Pinned by
`render_tree_retirement_preserves_independent_envelopes`.

A render object removed through a `PipelineCell` is detached at once and destroyed later
([ADR-0541](../../docs/adr/ADR-0541-a-removed-element-is-disposed-in-the-build-and-its-memory-is-freed-after-the-frame.md)):
it waits in the cell, outside the owner's borrow, for `PipelineCell::free_retired`, which the UI runtime calls
once the frame is out. A removal on a `PipelineOwner` that has no cell destroys at once. Every subscription a
render object of flui-objects makes is closed in `detach`, so none outlives its node. Pinned by
`a_freed_render_object_finds_its_pipeline_not_borrowed` and
`the_end_of_a_teardown_removes_every_member_and_freeing_goes_past_the_panicking_ones`.

### Pipeline callbacks run with no notifier guard held

The pipeline shares one notifier through `SharedNotifier`, whose lock never
leaves `notifier.rs`: every wake site and lifecycle event takes an owned
snapshot of its callback, releases the lock, and only then runs it (ADR-0287).
A wake on a worker thread, from a `RenderInvalidationHandle`, may therefore
re-enter a handle or wait for the owner thread while that thread replaces the
callback. A setter commits its replacement for every wake that starts after
it returns; a wake already in flight finishes with the callback it took, and
when it holds the last reference its thread destroys the displaced capture.
Setters retire the displaced callback after the lock is released, so its
destructor can mark a node dirty and wake the pipeline; a panic in it
propagates and leaves the new callback installed. Pinned by
`pipeline_callback_replacement_reentry`.

`set_semantics_enabled` commits the transition (the flag, the owner, the
root's semantics seed, and on disable the owner's teardown) before the
visual-update wake runs. The wake runs even when the teardown panics, and the
first panic is resumed at the end. Pinned by
`a_failing_semantics_transition_keeps_it`.

### Caught hit-test panics do not change sibling coordinates

A custom render object can catch a child's hit-test panic and continue querying
its other children. Scoped context transforms therefore own a matching RAII pop;
the raw push/pop API retains its explicit balancing contract. Driver offset,
node-transform and follower scopes restore the shared result's entry depth on
return or unwind, across both pending and globalized transform parts. Previously
a caught child panic left its transform active on the healthy sibling's entry.

`tests/hit_test_pipeline.rs` includes named `caught_*_scope_restores_hit_coordinates`
tests for offset, matrix, nested context scopes, explicit child offsets and driver
node scopes, including zero-offset override descent with no enclosing result
scope. Each catches an ordinary failure, checks the healthy sibling's
emitted global-to-local coordinates, and repeats the hit walk.

### Constraint diagonals preserve representable lengths

`BoxConstraints::max_diagonal` uses standard `hypot`: squaring large finite
lengths can overflow, and squaring tiny lengths can underflow, while their
diagonal remains representable. `tests/numerical_geometry.rs` uses independently
known scaled 3-4-5 triangles and preserves zero and unbounded results.

### Canvas clips belong to one fragment run

Painting a child may replace the parent's canvas, so the boundary is
deterministic: `PaintContext::canvas` state belongs to the current run; `paint_child` seals it and
later drawing starts with a fresh canvas. Effects covering children use the
`with_clip_*` layer scopes.

A picture holds one render object's output (ADR-0304 §2): the composer seals the
open run whenever the render object painting the next run changes, so a parent
that paints before and after an inline child yields three pictures, and a render
object that repaints changes only its own pictures
(`a_picture_run_holds_one_render_objects_output`). Two runs of one render object
still merge, when nothing between them paints (a child that draws nothing), except around a
repaint boundary child, slotted or not (ADR-0490 §6), and under a fragment clip at a parent of
several children: the mark taken before each of these seals the parent's open run (ADR-0490 §3). The
composer brackets each nonempty run with save/restore when merging them. Raw
command concatenation is insufficient: a clip recorded without an explicit save
remains active during replay and would incorrectly clip the parent's next run.
The cost is two replay commands per nonempty run. The facade readback test
`canvas_clip_stays_in_its_run_when_paint_child_splits_the_picture` checks the parent
clip, an unclipped child, and the resumed parent run through a real frame and GPU.

### A paint leaves out what a fragment clip hides

The paint walk returns how far each subtree's ink reaches (`Reach`, `src/pipeline/owner/paint/reach.rs`)
and carries down the rect that shows through the fragment clips open around a child (`Cull`), each
clip's own grown by one unit of the content (`EDGE`,
[ADR-0539](../../docs/adr/ADR-0539-a-clip-hides-what-lies-more-than-a-unit-past-it-whatever-map-stands-above.md)).
At a parent with
several children, a child of which no part shows there is not in the boundary's content
([ADR-0490](../../docs/adr/ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)): a clean
one whose kept reach is hidden is not walked; one that owes a paint and is laid out where the clips
hide its box is measured (`src/pipeline/owner/paint/measure.rs`): its nodes record their fragments as
they do in a paint, on a `flui_painting::MeasuringCanvas`, which answers the extent of each run and
keeps neither the run nor a paragraph's glyphs, and nothing enters the content; any other is
painted, and taken out through `FragmentComposer::leave_out` when no part of it showed. A drawing whose
painter states how far it reaches (`PaintContext::draw_within`) is not run by a measure, which takes the
bound for its extent, as a paint does. What shows is
decided run by run (`WalkReport::shown`), not by the reach of the whole, which may be the wider one a
measure answers. So the content depends on the tree alone, not on which paints came before, which is
what `Tester::recompute` compares. A subtree that holds a repaint boundary, or anything else the
scene reads besides its pixels, cannot be measured and is painted. What a measure reads of a caller's
(an annotation's value, a recorded paragraph) goes to the scene's owner and drops once the pipeline
is free (`FragmentComposer::let_go`).

A repaint boundary child is placed by its content's reach, moved to where it sits and grown by a
viewport's 250-unit cache extent (`KEPT_BOUNDARY_MARGIN`), and is left out past that: the pass
takes back its serve (`FragmentComposer::take_back`), and it keeps no record and no retained layer, so a
mark for paint inside it walks on to the boundary above (ADR-0490 §6).
A parent keeps the placement its record's reach gave until it is painted again; a boundary served
alone whose reach moved marks the records above it stale (`reach_stale`), and the first content up
the chain that placed one under a clip is painted again next frame.

Three things keep a subtree in whatever the clips are. It is `Pinned` when the scene reads it
besides its pixels: a leader, a follower, an annotated region, a mesh surface, a shader mask
or a backdrop filter, a paint that read its anchor. A transform scope or the node's own transform
effect opens the cull below it, since the clip is not mapped through the transform, and a node's own
blur, dilation or erosion opens it too, since what a clip hides may tell inside it once it is spread. And
a clip declared as an effect (`paint_effects`) narrows nothing, because a composited-layer update
replaces it without a paint.

A node under a filter of its own is one part, and reaches as far as its ink grown by the filter's
`ReachStep` (`own_reach.rs`, ADR-0447 §6): the sum of the filter's lengths rounded up to a power of two,
so a sigma that animates leaves its step seldom. The content keeps the step it was painted with. A layer
update that stays on it patches the layer, and one that leaves it is a paint. A filter no length bounds
(a tiled blur, a program, a transform stage) keeps the node in the content, and so does a boundary or
anything else no measure answers for below one that has a length. A filter that colours transparent
pixels shows wherever its clips do, with no ink under it.

The unit a clip is grown by follows from no map. It hides the same children under every pixel ratio and every transform
above it, one across a repaint boundary, one the content records and one that is an effect, so no child comes in or
goes for a change of any of them
(`a_map_above_a_clip_changes_none_of_the_children_it_hides`).

An update of a node's effects
that keeps their kinds and the step of a filter's reach patches the content and records nothing. One
the content cannot be patched for (an effect comes or goes, a step is left, the node was left out) is
served by a paint, and that
paint records the chunks below the node again, since a transform that comes or goes moves
where a parent under a clip cuts its runs
(`a_transform_effect_that_comes_or_goes_cuts_the_runs_below_it_again`).

A kept reach is a copy of what a paint of the subtree records, forgotten by whatever changes
that recording without a paint mark on the child: a composited-layer update forgets the reaches
over its node where it is admitted (`forget_reaches_over`), a change of the pixel ratio forgets
every one with the scene, and a pass that fails or unwinds drops them with its scratch, since
its retry has to walk to the flags and requests the pass took. A layout root that is poisoned
commits the paint mark a finished layout commits, so a child over it owes paint work.

A parent of more than 16 children steps over the hidden ones 16 at a time: a block holds the union of
the kept reaches of its children (`child_blocks.rs`, ADR-0490 §5), so a repaint of a long column
costs what it shows and one test for each block it hides. A block is of one layout of the parent; a mark or
a forgotten reach below the parent has each block ask its children once more.

A render object that wants its hidden children skipped clips in its fragment
(`PaintContext::with_clip_rect`), as the viewports do.
**Asserted by:** `tests/paint_reach.rs` and `tests/hidden_blocks.rs`, and
`a_scrolled_column_paints_its_visible_rows_and_matches_its_recomputation` in `flui-widgets`.

### Set positions belong to members and totals belong to collection containers

The lazy host stamps a `LazySlot` (ADR-0453 §4) into each resident's parent data, which for a list
holds a `SliverSlot { logical, semantic }`. A missing semantic position denotes a non-member, such as a
separator. Automatic membership retains the host's generational `RenderId` and
does not allocate an indexing render node. Explicit `IndexedSemantics` inside a
row's semantics boundary takes precedence after fragment folding.

The effective `SemanticSetMapping` separately installs its declared total on the
lazy host. That host forms a real List/Grid semantics boundary, included by
AccessKit's common filter. Neither resident count, render-child count nor an
unknown-length layout probe supplies a total. `SliverSlot` and per-child parent
data carry no total. AccessKit receives the position on the member and the count
on its container.

Authored indexes belong to the nearest authored collection; lazy membership names
its actual host. AccessKit's ancestor lookup cannot express an unknown nested
set that stops a known outer total. The projection conservatively withholds
managed ancestor totals that would give such a member an unrelated count. It
retains the original declaration, so later replacement restores the count.
A subtree kept from the last pass is held to the sets and tables of its place
again, and one that stands under others makes the pass walk a second time and keep
nothing. See ADR-0227 and ADR-0483 §5.

Widget rows
`lazy_collection_totals_reach_the_real_consumer_after_incremental_updates`,
`collection_consumer_preserves_unknown_and_explicit_nested_sets` and
`collection_consumer_uses_member_totals_for_separated_and_composed_delegates`
feed actual delivered incremental packets to `accesskit_consumer::Tree` and call
`size_of_set_from_container(common_filter)`. They cover virtualization, growth,
empty/repopulate, separators, composition, independent and nested sets, explicit
index precedence and authored collections. The isolated render-object row
`harness_indexed_semantics_reports_its_index_and_only_republishes_on_change`
continues to cover direct index replacement.

A stamped item whose own node forms none (a `Padding` over a `Column`) hands
its position to the fragments it forwards. One logical item is one member: only
the first fragment carries it, so a row that forms two controls does not
announce both as "item 1", and a position declared anywhere in the item, a
descendant boundary included, is that member's and suppresses the stamp.

The same post-assembly pass (`reconcile_collections`) holds every place to the
set and table it actually sits in once the tree is built, so a node the clip
dropped imposes no scope. A position past its known set's size, and a cell, its
spans or a row outside its known table, is not published: the consumer would
read "item 8 of 3" or "row 5 of 3". A set is any node that declares a size, a
lazy host, an authored `SemanticsCollection` or a `Semantics` with
`size_of_set`; a role-less one publishes as a List.

`collection_semantics` in `crates/flui-widgets/tests` reads tables, trees,
levels, sorted headers, hand-built lists and these limits the way an adapter
does.

### A layout lends each child's parent data to its parent

**Rule:** a child's parent data belongs to its parent. While a parent lays out, the walk moves
each child's parent data out of the child's node into that child's walk state (`LentChildren` in
`pipeline/owner/subtree_arena.rs`), the parent reads and writes it there through
`child_parent_data`/`child_parent_data_mut`, and the walk moves it back when the parent's frame
ends, on success, on an error and on an unwind alike. What the parent wrote (a lazy list's
`layout_offset`, a default its typed bridge created on first access) is what the child keeps.

**Why lent rather than copied:** copying each child's parent data into the walk state costs one heap
allocation per child per laid-out parent, and a parent's writes would never reach the child. The
node cannot keep the data in place for the parent to borrow, because laying out the child takes a
`&mut` to the child's node. Moving the box out and
back is two pointer writes and no allocation.

**What makes it sound:** the lease holds the `&mut RenderTree` for the whole walk and child builds
are deferred until it ends, so no node is inserted, removed or given new parent data while its
parent holds it, and nothing reads a child's own parent data during the child's layout. A child in
flight (a cyclic edge to an ancestor) is never lent. Only the node the child names as its parent
borrows it: a torn list that names a child another node owns reads a copy of what the node holds
(none while the owner's frame, above it, has it lent), and the copy goes nowhere. A
child listed twice is lent to its first slot, the second reads none, and nothing the second
creates replaces what the first returned. Tests: `a_child_keeps_the_parent_data_its_parent_left_it`,
`a_child_listed_twice_keeps_what_its_first_slot_wrote`,
`a_torn_list_reads_a_copy_of_a_child_it_does_not_own`,
`a_sliver_list_child_keeps_the_layout_offset_its_list_wrote`.

The intrinsic, dry-layout and dry-baseline query walks still read a copy.

### A layout stamps the children it laid out; paint and hit-test skip the rest

**Rule:** a multi-child render object that lays out a *subset* of its children — a lazy sliver's
band, anything virtualised — leaves the rest holding an offset and a size from an earlier pass.
Each object could keep the discipline itself by tracking its own child list and painting only
what it laid out.

**Choice:** the pipeline enforces it instead. A layout advances its own `layout_generation` and
stamps it onto every child it laid out (`placed_generation`); the paint driver and the hit-test
walk skip any child carrying a different value. Every multi-child object gets the property
whether or not it remembered to ask for one.

**Why it cannot live in the render object:** `PaintContext` exposes neither parent data nor a child's
logical index, so an object cannot tell paint which of its children this pass placed. A per-object
band field or reliance on the frame evicting out-of-band
residents before paint runs (ADR-0017) would each be a workaround for a property the pipeline can
hold once.

Eviction is not a backstop for every out-of-band child. Keep-alive (ADR-0056) makes a held child
stay attached and unlaid indefinitely, so this stamp is the **sole** mechanism keeping it off
screen, out of hit-test, and out of the semantics tree. The semantics gate therefore ships with
keep-alive.

**Three constraints on the implementation:**

1. The stamp keys on `layout_child`, **not** `position_child`. Twelve single-child proxies
   (`Opacity`, `RepaintBoundary`, `Transform`, …) lay their child out and never position it,
   because the offset is implicitly zero; gating on positioning drops every one from paint.
2. The generation advances at the layout **commit**, not at layout entry. Advancing at entry lets
   any early return in between — a protocol error, a poisoned descendant — move the parent forward
   while stamping nobody, which unplaces every child and takes the subtree off screen.
3. The stamp carries the **parent's identity** as well as its counter. The counter is per-parent,
   so every parent that has laid out N times has issued the number N, and a `GlobalKey` relocation
   makes the collision reachable: a child stamped `2` by parent A, reparented onto a B that has
   never laid out, would pass B's first real layout — which also reaches `2` — despite B having
   laid out nothing, and would then paint at A's offset.
4. `placed_generation` starts equal to a parent's initial `layout_generation`, so a child whose
   parent has not laid anything out **yet** counts as placed. The gate may only remove a child a
   parent demonstrably *stopped* laying out; absent evidence it paints. Without this, any parent
   that never lays out its children — served from cache, or laying out by a path of its own —
   hides its whole subtree.

Marked paths: box `layout_child`/`position_child` (typed and erased), sliver the same, and both
cross-protocol methods (`layout_sliver_child` on the box side, `layout_box_child` on the sliver
side). The last two were found by test failures, not by reading.

**All three walks are gated.** Semantics was deferred at first, because
`harness_merge_semantics_collapses_descendant_boundaries` lost a descendant's `is_button` under
the gate — a merge folds a descendant's configuration regardless of geometry, so excluding an
unplaced child loses its label and role as well as its position.

That objection dissolved once the stamp carried the issuing parent's identity (constraint 3
above). A child its parent has **never** laid out reads as placed, because `placed_by` is still
`0`; only a child a parent once laid out and then *stopped* laying out is excluded. The merge
harness has the first kind — a `Single`-arity object mounted with two children — and is untouched.

And for the case the gate exists for, a lazy sliver's out-of-band resident, exclusion is not a
worse trade: an off-screen or kept-alive child should publish no semantics at all. Announcing one
at a rect from a pass that no longer holds sends a screen reader somewhere with nothing on it.

**What the stamp cannot express, recorded rather than left to be rediscovered.** Because an
unstamped child reads as placed, exclusion is history-dependent: a child laid out and *then*
skipped is dropped, while one skipped from its very first pass was never stamped and is still
announced. Two identical final trees can therefore expose different accessibility trees. The
asymmetry is not removable *at the stamp* — requiring one instead of accepting its absence
regresses `harness_merge_semantics_collapses_descendant_boundaries` (verified: the descendant's
`is_button` is lost), which is the same objection that deferred this gate in the first place.

It is removable one layer up: `RenderBox::visits_child_for_semantics(child_slot, size)` lets
a parent drop a child it structurally does not present, independently of layout history. The stamp
answers "did this pass place you"; the visitor answers "do I present you at all". `RenderTheater`
was the reachable case and overrides it from `skip_count` — see
`harness_theater_offstage_from_the_first_pass_publishes_no_semantics`, which is red without it.

**A skip must drop the cached output too.** `run_paint`'s residue scan clears the dirty flag of
any node the descent did not reach. For multi-root and detached subtrees it does so with a warning;
this gate makes a third case reach it, logged at `debug`: a child that received a paint-only
update while unplaced. Clearing the flag while keeping the boundary's record is what makes
that lossy, because a child placed again under unchanged constraints short-circuits its own layout
and requeues nothing, so the stale content is kept as it is and the update is gone for good. The
scan marks the record stale alongside clearing the flag, so the next frame that reaches the
boundary repaints it into the same scene node; this also covers the detached-subtree case.

**Pinned:** the hit-test gate by
`harness_placed_generation_gate_excludes_a_dropped_child_from_hits` and the semantics gate by
`harness_placed_generation_gate_excludes_a_dropped_child_from_semantics`
(`crates/flui-objects/tests/render_object_harness.rs`). **Unasserted:** the paint gate and the
stale mark on the record. A test for any of them needs **two frames**: a child never laid out at all has
size zero and paints nothing regardless, so a single-frame version passes with the gate removed.
`FrameRun::run_frame_again` exists for it.

### A transform a sliver places a child under is part of the placement

A sliver's layout may name a matrix beside the offset (`SliverLayoutContext::place_child_under`,
[ADR-0544](../../docs/adr/ADR-0544-a-lazy-slivers-layout-places-a-child-under-a-transform-and-a-list-wheel-is-one-such-sliver.md)
§1). It is staged for the pass and committed with the offset, on success alone and under the same
generation stamp, so no layout that failed and no paint writes one. The tree keeps the matrices by
child (`storage/child_transforms.rs`) and each child one bit in its flags: a reader of a child without a
transform pays for the flag test and nothing else, and `RenderState` has not grown (a `const`
assertion in `storage/state.rs`).

`RenderTree::child_step` is the one composition of the step from a child to its parent: the parent's
paint transform, or the content a motion track moves, with the child's offset, then the child's
transform. Coordinate queries, `child_placement` and the semantics walk multiply by it. The hit walk
maps the other way (`hit_through_child_transform`), and paint opens a resting layer that holds the
offset and the matrix and paints the child at its origin, so the child's recording is kept when either
changes.

Three rules follow for the paint walk. A clip open around the child is not asked whether it hides it
(`FragmentReach::open_transform`), and a measure stops at it. A block of children that holds one learns
nothing, so it is never stepped over. The layer space of the child begins at its place and not at the
content's origin, so a slot records where (`RelativePlacement::space`), from which a boundary served alone derives
its paint anchor.

A placement that is not finite is refused, and its child is stamped one generation behind: a child
nobody stamped counts as placed. A box places no child under a transform and clears what a sliver left on
a child it takes over. `tests/child_transforms.rs` holds each of these.

### A composited-layer update republishes the enclosing boundary's content; no node is promoted to a boundary

**Choice:** giving the render object its own layer to mutate in place would
require the object to BE a repaint boundary and require ref-counting plus
explicit disposal to manage that layer's lifetime.

FLUI does neither. A boundary's `BoundaryContent` is a flat stream of entries
(effect layers, chunks and slots for nested boundaries), so a node's own
effect layers are addressable by index inside the ENCLOSING boundary's
content (`effect_slots` of its `BoundaryRecord`). An alpha change rebuilds
those entries through the same `own_effect_layers` constructor the paint walk
uses, at the origin the record holds, and republishes the content at the same
scene node through `SceneWriter::with_effects`, sharing the entry stream
(`refresh_boundary` in `src/pipeline/owner/paint.rs`, `layer_patch` in `paint/layer_updates.rs`),
with the node still an ordinary non-boundary and nothing repainted. The pass
stages only the new content and the boundary's placement
(`RefreshOutcome::Patched`); the committed record keeps every other field. The pass settles every queued
update as a patch or a paint before it serves a boundary (`settle_layer_updates`), so a boundary below
one whose patch is refused is placed by that paint and not by the reach its record had
(`a_boundary_below_a_refused_patch_is_placed_by_the_reach_it_has`).

**Alternatives:** promoting the node to its own repaint boundary — rejected on two grounds. (a) It buys
nothing: the enclosing boundary's content is already what gets republished,
so promotion adds a scene node and a whole recorded content per node to reach
a position already reached. (b) It needs `is_repaint_boundary()` to vary at
runtime, which the storage flag does not support — see the
`IS_REPAINT_BOUNDARY` note below.

**Accepted trade-off:** three of them, all narrowing WHEN the fast path applies,
never whether the frame is correct.

1. **An effect a render object still records as a fragment scope from
   `paint` has no update-only path.** `RenderClip<S>`
   (`crates/flui-objects/src/proxy/clip.rs`, by its `clip` hook)
   and `RenderFlow` (`crates/flui-objects/src/layout/flow.rs`
   — `paint_effects`) report their clip through the value instead, so this
   trade-off covers whatever a producer still pushes from `paint`. Rather
   than a list this entry would have to keep in sync by hand every time a
   producer moves, enumerate the producers directly: `rg -n
   "with_clip_rect\(|with_clip_rrect\(|with_clip_path\(|with_shader_mask\(|with_backdrop_filter\("
   crates/flui-objects/src`. Today that returns the overflow-gated clips,
   which clip to the node's own size while a child lies outside it: the
   boxes whose layout writes an `OverflowClip` record and paint the clip
   it answers (the list and the rule are in
   [flui-objects' "An overflow clip is one answer, written when layout commits"](../flui-objects/ARCHITECTURE.md#an-overflow-clip-is-one-answer-written-when-layout-commits)),
   and the viewports of slivers, gated on their own `has_visual_overflow`; the
   other own-size clips (the toolbar's overflow, the editable text's
   bounds, each carousel item's mask); `RenderPhysicalModel`/
   `RenderPhysicalShape`'s own clip around their shadow-and-fill draws; and
   the backdrop-filter and shader-mask scopes (`RenderBackdropFilter`,
   `RenderShaderMask`, the shimmer mask), the hits that are not clips at
   all, pushed because `PaintEffects` has no field for either effect yet.
   Re-run the command before trusting this sentence; "Deferred producers"
   below records why each is out for now.
2. **A nested boundary's update is served from its own record
   ([ADR-0253](../../docs/adr/ADR-0253-retained-paint-captures-hold-slots-for-nested-boundaries.md)).**
   An enclosing content holds a slot where the nested boundary sits, not a
   copy of its layers, so a layer update republishes the one content that owns the
   node and the enclosing boundary keeps its content whatever is nested in it. There
   is no second copy that could stay at the old value.
   **Asserted by:** `retained_frames_match_a_full_repaint_over_random_trees_and_marks`
   (`tests/nested_boundary_capture.rs`), which updates alphas under nested
   boundaries between frames.
3. **A root that is a repaint boundary is published like any other; a root
   that is not one repaints every frame it is dirty.** `paint_owed` places the
   root through `place_boundary` when `RenderRoot`-style roots declare
   themselves boundaries, so a nested mark keeps the root's content and a
   layer update under it republishes that content. The next paint after a pixel-ratio change
   forgets every record, since the recorded output was made for the old ratio.
   **Asserted by:** `a_root_boundary_is_replayed_when_only_a_nested_boundary_repaints`,
   `a_layer_update_under_the_root_boundary_patches_the_retained_root` and
   `a_pixel_ratio_change_drops_the_retained_output`
   (`tests/nested_boundary_capture.rs`).

**Replacement tests:** `an_alpha_change_updates_the_layer_without_repainting_the_subtree`
and `a_pass_that_unwinds_does_not_downgrade_a_real_repaint_to_an_update`
(`tests/retained_boundary_layers.rs`) and `a_layer_update_republishes`
(`tests/boundary_contents.rs`), plus pixel equivalence against a forced
repaint in the facade's `tests/composited_layer_update_readback.rs`. The
republished content keeping the patch on the following frame (a test for it needs three frames — a
two-frame version cannot see a lost patch), the repaint fallback for a
structural alpha change, and a same-frame repaint winning over a layer update
outside a failed pass: **Unasserted:** no test pins this.

**The static sliver opacity.** An alpha change is served as a layer update
on every opacity node: `RenderOpacity`, the animated opacity nodes on BOTH
protocols (one `RenderAnimatedOpacity`, whose value marks
a layer update), the static one in a sliver tree included. The static sliver node is
never a repaint boundary, so an update
that only marks paint would cost a full subtree repaint on every alpha tick.

A change of `RenderOpacity` reports `COMPOSITED_LAYER_UPDATE` instead.
Promoting the node to a boundary is unnecessary: a flat content makes any node's effect layers
addressable inside the ENCLOSING
boundary, so the sliver needs no boundary of its own to be served.

A step to or from an alpha of 0 (the subtree is not painted) or 1 (it is painted
without a layer) still repaints, since one side of it has no layer to patch.
Pinned by `harness_static_opacity_changes_report_their_exact_impact`.

A test over the Sliver protocol would be the first coverage of the update-only
path there at all. What that buys is narrower than "the machinery is
protocol-agnostic" and worth stating exactly: `RenderNode::paint_effects()`
(`crates/flui-rendering/src/storage/node.rs`) resolves `size` per protocol
(box → committed `geometry().unwrap_or(Size::ZERO)`, sliver →
`absolute_paint_size()`) and calls the render object's `paint_effects(size)`
the same way in both arms, so every field of the value — opacity included —
now rides the one protocol split, not a dispatch specific to alpha. What such
a test pins is that a sliver's `RenderSliver::is_repaint_boundary` is honoured
by the layer-update walk — without it the walk reaches the viewport paint root
and degrades to a plain repaint, which is how it fails when the setter is
reverted. The one place the protocols genuinely diverge is the
`size` argument `paint_effects` is called with (`geometry()` for a box,
`absolute_paint_size()` for a sliver); the `effects` of `RenderOpacity`
never set `transform`, so the transform arm of `own_effect_layers` stays
unexercised for slivers.

Every opacity object, static or animated, box or sliver, visits its child's
semantics when its opacity is positive or its `always_include_semantics` flag
is set, so a fully transparent child is hidden from assistive technology as it
is from sight unless the widget keeps it (`Opacity`, `SliverOpacity` and
`FadeTransition` expose the flag; `AnimatedOpacity` leaves it off). The static rows are
`harness_static_opacity_visibility_controls_semantics_and_actions` and the
widget table `transparent_opacity_hides_semantics_unless_always_included`.
A zero crossing publishes the sample and admits all required paint and
semantics work together before waking the owner. The public harness row
`harness_animated_opacity_semantics_follow_accepted_visibility` covers both
protocols, both flag values and repeated visibility changes. The opacity
completion rows also cover final semantics delivery after channel backpressure
or a failing wake, when no later animation sample can retry.

**`RenderTransform`.** A transform change is also served as a layer update.
The transitions (`SlideTransition`, `ScaleTransition`, `RotationTransition`)
build `RenderAnimatedTransform`, not a `RenderTransform`: it takes the same layer-update path from the
reading of its animation, and states the animation's motion with each
(`flui-objects`; see that crate's `## Mapping decisions`).

FLUI reports `COMPOSITED_LAYER_UPDATE` for a matrix change that stays within the
layered range, on the same flat-content argument as the opacity cases: the
layer is addressable inside the enclosing boundary's content, so nothing is
promoted. The `paint/transform_matrix_change` benchmark compares the update arm with a
repaint on an inline and a layered shape (see "the clip family" below for the command).

Two things this costs, both deliberate:

1. **The matrix is the `transform` field of `paint_effects`, and not a
   `FragmentOp::PushTransform` inside `paint`**: only the field is patchable. A box whose
   clip lies outside its matrix has both fields, since the fixed nesting puts the transform
   innermost: `RenderFittedBox` states them by the hooks `clip` and `present`.
2. **A translation at rest keeps the no-layer fast path**: `paint_effects`
   reports no transform and `RenderObject::own_move` says how far the whole node is shown from
   where it lies, which the paint walk adds to the node's place. `drawn_transform` and
   `apply_paint_transform` compose it by default, so no render object adds it to a draw call or a
   child's offset. The move is the innermost of the node's own effects, as a transform is: a clip or
   a group of the node stays where the node lies. So the fork
   between a layer and an offset is a layer-count change and the setters report
   `PAINT` across it, as they do across singular and non-singular. A transform
   states its motion with its matrix (`PaintTransform`, `TransformMotion`, ADR-0425 §2),
   and a moving translation keeps its layer, because patching it on every frame
   is cheaper than repainting the moved subtree; `PaintTransform::needs_layer`,
   `move_without_layer` and `is_collapsed` own the fork. This is what keeps a static
   `Transform.translate` from paying for a layer.

**Tests:** pixel equivalence against a forced repaint,
`the_transform_update_path_and_a_repaint_produce_the_same_pixels`
(`tests/composited_layer_update_readback.rs`). The layer-tree side — the
update skipping the subtree repaint, its republish of the patched content, a
patched subtree matching a full repaint at every benchmark size, and the
same-frame layout invariant the next entry states: **Unasserted:** no test pins
this.

**`RenderRotatedBox`.** A change of the turn marks as little as it moves (`turn_change`,
`crates/flui-objects/src/layout/rotated_box.rs`). The same turn some full ones apart marks
nothing. A change between odd and even exchanges the axes the child is laid out in and marks a
layout. Between the two odd turns only the matrix differs, and both are layers, so the change is a
`COMPOSITED_LAYER_UPDATE | SEMANTICS`, served as a `RenderTransform`'s is. Between the two even
ones it is a `PAINT | SEMANTICS`: no turn shows the child where it lies, without a layer, and a
half turn has one.

The recorded origin stays valid for a patch, because a layout of the box reads the turn by its
parity alone, and a change that moved the box, of its own or of anything else inside the boundary,
marks a paint, which a queued patch gives way to (`PaintQueue::enqueue` never downgrades). A box
without a child has no matrix to patch: `layer_patch` finds no slot for it and the boundary is
painted again. A mark before the first frame is refused, since a fresh node owes its first paint.

**Benchmark:** `paint/rotated_box_turn_change`, with the shapes, the sizes and the command of "the
clip family" below.

**Tests:** `a_turn_marks_what_it_moves` (`crates/flui-objects/tests/harness/one_child_boxes.rs`) holds the
table of marks.

**The clip family: `RenderClip` and `RenderFlow`.** The design is not specific
to opacity, transform, or rotated boxes; it applies to any node's own effects:

> Serving a layer-property change without a repaint would normally require a
> node that IS a repaint boundary, owning its own layer, at the cost of an
> `OffsetLayer` and a recorded content per node. FLUI reads one
> `PaintEffects` value from any node and builds its layers inside the
> ENCLOSING boundary's flat content through one constructor with two callers,
> so every effect expressed through the value is patchable with no promotion,
> no layer ownership, and no per-class override; the value fixes the nesting
> (opacity outermost, transform innermost, node-local shapes between), which
> is what lets a single per-position layer-kind compare stand as the whole
> structure guard.

Concretely, for clips: a border radius, a clip shape, a path
source token, or `clipBehavior` itself changes as a layer patch inside the
enclosing boundary's content, through the `clip` hook of `RenderClip<S>`
(`crates/flui-objects/src/proxy/clip.rs`).

**Per-producer accounting.**

- `RenderClip<S>` (rect / rrect / superellipse / oval / path): a change of the shape reports
  `COMPOSITED_LAYER_UPDATE | SEMANTICS`, and a change of the clip behaviour
  `COMPOSITED_LAYER_UPDATE`, with `SEMANTICS` where it switches to or from
  `Clip::None`: `describe_approximate_paint_clip` clips the children's
  semantics only while a clip applies, while two clipping behaviors clip
  them alike. No change is
  structural: a `PaintClip` at `Clip::None` is still a layer the pipeline
  builds, and the engine skips pushing it —
  `ClipRectLayer::is_clipping()`/`ClipRRectLayer::is_clipping()`/`ClipPathLayer::is_clipping()`
  (`crates/flui-layer/src/layer/clip_rect.rs` and its rrect/path
  siblings) gate `LayerDispatcher::enter_layer`/`exit_layer`
  (`crates/flui-engine/src/layers/dispatcher/layer_scope.rs`), so crossing `Clip::None` never
  changes the layer count. **Unasserted:** no test pins this. A token-driven path clip is reported as
  `PaintClip::PathTarget` (`PathClip::cut`) and
  resolved exactly once, by the walk, never by the update and never on a
  coordinate query: building the descriptor runs no caller code. A
  fixed `Path` a shape holds is cloned into the descriptor, sharing its built curves by
  refcount, never copied.
- `RenderFlow`: its clip is gated on `clip_behavior == Clip::None`
  (`paint_effects` answers `None` there, a whole-box
  `PaintClip::Rect` otherwise) rather than reported unconditionally the way
  `RenderClip`'s is — so `set_clip_behavior` stays `PAINT | SEMANTICS`: a
  change across `Clip::None` adds or removes the layer, the one structural
  transition a patch cannot express. This makes `RenderFlow` the production
  type behind the structural-refusal oracle, and it exercises the clip arm
  of `own_effect_layers` on every Flow frame that clips at all; its
  per-child transforms stay in `paint` (Deferred, below). The two
  conventions coexist deliberately — `RenderClip`'s clip is always a layer
  (a property), `RenderFlow`'s is an absence at `Clip::None` (derived from
  the same field it reads for the gate). The `clip` hook has both: `Some` at `Clip::None` is a layer,
  and `None`, the answer of `RenderFittedBox` and `RenderConstraintsTransformBox` while nothing
  leaves them, is none. A future reader should not
  "fix" either toward the other.

**Benchmark** (`cargo bench -p flui-rendering --bench paint -- '_change/(inline|layered)/(update|repaint)'`):
every `paint_effects` producer has an update arm and a repaint arm on an `inline` shape
(leaves share the boundary's content) and a `layered` one (every leaf is its own repaint
boundary), at several sizes. The update arm rebuilds only the producers' effect layers and
republishes the content; the repaint arm re-executes `paint` over the boundary. The figures
are not recorded here: run the command.
The path-clip ratio sits below the rest for a stated reason: `resolve_path_clip`
runs the registered clipper exactly once on BOTH arms — once to rebuild the one patched
layer, once as part of the whole-subtree repaint — which compresses the ratio toward 1x and
cannot push it below 1x.

**Replacement tests:** the pixel oracle,
`the_clip_update_path_and_a_repaint_produce_the_same_pixels`
(`tests/composited_layer_update_readback.rs`, which CI's `test` job runs as a GPU readback). The layer-tree
side — a border-radius change updating the clip layer without repainting the
subtree, two path clips under one boundary resolving in paint order, and a
different radius producing different pixels: **Unasserted:** no test pins
this.

**Deferred producers.** Not served by this change, each for a stated reason:

| Producer | Why not now | Trigger | Shape when reopened |
|---|---|---|---|
| `RenderBackdropFilter` filter/blend (each field -> `PAINT`) | `BackdropFilter` pushes its layer through `with_backdrop_filter` on repaint | a backdrop filter animated by its value without boundary re-record (a blur is stated once as a track, ADR-0439 §2) | `backdrop_filter:` field at a fixed position (alpha does not commute, position decided at the field) |
| `RenderShaderMask` | no widget; its shader is lane-resolved like a path clipper | the `ShaderMask` widget | `shader_mask:` field with a walk-resolved target, as `PathTarget` |
| `RenderPhysicalModel`/`RenderPhysicalShape` | shadow + fill are display-list content, and a descriptor clip wraps own draws | `Material` implicit elevation/shape animation (`_MaterialInterior`) | seal a drawing scope-owner's own draw runs into a picture of their own and re-record only that picture on a property change; measure the layered shape first; needs an ADR |
| `RenderFlow` per-child transforms | variable fragment | an animated `Flow` delegate in the catalog | re-record the flow's own fragment (a per-node picture re-record, not a layer patch); the `paint_effects` clip stays the prefix outside it |
| Overflow-gated clips (the `OverflowClip` keepers [flui-objects lists](../flui-objects/ARCHITECTURE.md#an-overflow-clip-is-one-answer-written-when-layout-commits), whose clip is the record's answer and `clip_behavior`, a hard edge for `RenderSingleChildViewport`, and the viewports of slivers, on `has_visual_overflow && clip_behavior != Clip::None`; rect = own size) | no patchable property | none; re-check the enumeration when one gains a property | n/a |

The market survey behind this shape (`AGENTS.md`, "Design stance": other frameworks are a checklist of edge cases) covered
Compose, SwiftUI, Slint, GPUI, and Masonry/Xilem; Compose's
[`Modifier.graphicsLayer`](https://developer.android.com/reference/kotlin/androidx/compose/ui/graphics/graphicsLayer.modifier)
is the closest market analogue — one declarative value per layer (`alpha`,
`clip` + `shape`, the transform fields, `renderEffect`, `blendMode`) whose
property-only changes update the retained layer without re-recording the
display list, the same contract `PaintEffects` gives FLUI.

### `RenderRotatedBox` reports a baseline only for an even turn

**Choice:** a baseline is a layout line. An even turn keeps the box's size and
its horizontal axis, so the box takes part in baseline alignment exactly as
its unrotated self would — the child's baseline is forwarded unchanged and the
glyphs flip in place at turn 2. That is the model every draw-time rotation
uses: `RenderTransform` here (a proxy, with
`Children = Through`), Compose's `Modifier.rotate`, SwiftUI's
`.rotationEffect`. An odd turn rotates the baseline axis into the vertical, so
there is no horizontal baseline to offer and the box is treated like any child
without one. A baseline-aligned `Row` therefore places an even-turn box where
its child would sit and an odd-turn box at the cross start; the dry query
answers the same way rather than asserting.

Every query answers from one hook, `line`, by the parity of the turn. The live one matters most:
the reader of a rotated box's baseline is a parent that aligns its children by it, in its layout.

**Alternatives:** report no baseline for any turn, which loses the identity case for nothing.
Forward only at turn 0, or mirror the line to `height − baseline` at turn 2: a change between the
two would then owe a layout, for a case no animation of a framework drives (a `RotationTransition`
drives `Transform::rotation`).

**Tests:** `only_an_even_turn_has_the_line_of_the_child`
(`crates/flui-objects/tests/harness/one_child_boxes.rs`), the live line and the predicted one at all four
quadrants.

### A repainted boundary keeps the chunks that owe no paint or draw the same

**Rule (ADR-0304 §2):** a repaint reruns the `paint` of what the rule after this one does not take over, but a
chunk keeps the `Arc<Chunk>`, and so the `ContentVersion`, that the boundary
published before at the same owner and ordinal when the paint that sealed it
is clean, or when the run it sealed draws as that chunk does
(`DisplayList::draws_as`); otherwise `seal_picture` mints a new version
(`pipeline/owner/paint/kept_chunks.rs`). The comparison is what keeps the
chunk of an ancestor a descendant's mark walked through: each carries
`NEEDS_PAINT`, so none is clean, and without it a change at any depth would
damage every background above it
(`a_render_object_above_a_change_keeps_the_chunk_it_records_again`). A paint
is clean, and keeps its chunks unread, when:

- its render object owes no paint work: no `NEEDS_PAINT`,
  `NEEDS_COMPOSITED_LAYER_UPDATE`, `PAINT_CHANGED` or `LAID_OUT_SINCE_PAINT`.
  Layout marks paint only on a dirty root and on the boundaries it lays out,
  so any other node that laid out says so through `LAID_OUT_SINCE_PAINT`, set
  where the arena lays a node out past its cache. Its parent laid out too, so
  the placement rule below already holds it back; the bit says so at the
  node itself;
- it is `placed_as_before`: the content's root is, and a child is when its
  parent was, carried neither `LAID_OUT_SINCE_PAINT` nor `PAINT_CHANGED`, and
  read no paint anchor. `PAINT_CHANGED` is the bit
  `Scheduler::commit_needs_paint` sets on the node a mark names, layout's
  marks included, and not on the ancestors the mark walks through. A child's
  origin is its parent's plus the offset the parent's layout, or its paint
  from its state or its anchor, gave it, so this holds the origin to the
  previous one without storing either. A child its parent paints a second
  time in the content is not placed as before, and neither is its subtree
  (`PaintedSlots`, one step per child in any paint order);
- it read no paint anchor (`FragmentRecorder::anchor_read`): an anchor outside
  the boundary moves against it with no bit set inside;
- the previous content can be trusted: a pass after one that failed or
  unwound (`PipelineOwner::unrecorded_paint`) keeps nothing, since that pass
  cleared the flags of the nodes it painted without committing their output,
  and neither does a record the residue scan marked stale.

The paint that reaches a node takes its bits, so each speaks of what happened
since the node's last paint.

**Why that is enough.** A chunk holds the runs of one paint of its owner: the
commands that paint records between the entries of its children and of its
effects. A run of another paint seals the open chunk, and only a first paint,
whose ordinals count from zero, is clean, so owner and ordinal name the same
run in both contents. Those runs depend on the owner's state, its layout, its
origin and its anchor, which the rule above covers. Where its runs are cut
into chunks depends on which children add entries between them, and a child
that starts or stops adding one is marked: the mark walks up through the owner
to the boundary, unless it meets a node marked already, whose own mark walked
the same way. Effects are entries of their own, so a composited-layer update,
which marks no ancestor, changes no chunk. A kept chunk sits in the new content
under the same owner, ordinal and version, so the scene's damage pairs it with
itself and the engine's recording cache replays it.

**A missing mark is visible.** A render object that changes what it paints
without marking itself owes no paint, so its paint is clean and keeps its old
recording unread even when its boundary repaints for another reason: the
comparison runs only for a paint that is not clean
(`a_render_object_no_mark_walked_through_keeps_its_chunk_unread`).

**Nothing is stored for it.** The lookup reads the previous content's entries:
a forward scan from a cursor and, after the first miss, an index of that
content's chunks in the pass's scratch (`ChunkIndex`), so a reordered content
costs one pass over it.

`boundary_contents::a_repaint_keeps_the_chunks_of_the_render_objects_that_owe_no_paint`,
`a_chunk_that_moved_in_its_boundary_is_a_new_recording`,
`a_chunk_its_parent_paints_elsewhere_is_a_new_recording`,
`a_chunk_that_read_its_paint_anchor_is_a_new_recording`,
`a_render_object_above_a_change_keeps_the_chunk_it_records_again`,
`a_render_object_no_mark_walked_through_keeps_its_chunk_unread`,
`the_pass_after_one_that_unwound_keeps_no_chunk`,
`a_chunk_holds_one_paint_of_its_render_object` and
`a_render_object_painted_twice_owes_paint_on_both_paints`
(`tests/boundary_contents.rs`) pin the rule; flui-engine's
`a_repainted_boundary_replays_the_chunks_that_did_not_change` pins the replay
and its pixels on lavapipe.

### A repaint takes over what its clean children left, and calls none of them

**Rule (ADR-0304 §2):** a child painted beside siblings, or in a space of its own, leaves one run of each list
of its boundary's
content: a `Stretch` (`pipeline/owner/paint/stretches.rs`). A repaint of the content copies it
(`ContentBuilder::splice` and the composer's `take_over`) and calls no render object of the subtree when

- the child owes no paint work (`owes_paint_work`), which a mark or a layout anywhere below it in the
  boundary sets on the way up;
- it stands at the same `Spot`: every field of its `PaintSite` a recording can depend on. `Spot` takes a site
  apart by name, so a field added to the site does not compile until someone decides whether it counts.
  Its origin and space count within a rounding, its clips within one too or by whether both show all the
  child reached, and the
  space and the anchor only where something in the stretch is told of them (`Spot::records_alike`);
- the stretch is settled. What changes below a child with no mark that reaches it, a queued boundary or a
  composited-layer update, forgets the reach kept over it and unsettles its stretch in the same call
  (`ReachCache`);
- the stretch is of the content published before. It names the paint that left it (`PaintSerial`, never the
  same for two) and the child whose stretch holds it, and both have to be the ones the walk came through;
- each boundary slotted in it has a committed record that owes nothing.

**Places are relative.** A stretch says where it begins in the one around it, so taking a group over or moving
it in the content writes one stretch and leaves the ones inside it true.

**What keeps none.** The only child of its parent, but in a space of its own: the parent's stretch holds it.
A child painted twice in one
content, every child of a content in which a repaint boundary was painted twice (all its slots but one go when
the content ends, ADR-0304 §3), a child left out by a clip, and anything after a pass that unwound, which clears them all. The
stretches inside such a child go at the start of a later pass, once twice as many are kept as the last look left or one pass added
(`Stretches::drop_out_of_use`).

**A missing mark is visible** here too, for the whole subtree.

**Tests:** `tests/taken_over.rs`;
`random_edits::a_retained_scene_is_a_fresh_one_after_random_edits` compares every frame with a fresh owner's;
`hidden_blocks::a_row_that_changed_while_it_was_not_painted_is_looked_at_when_it_is` moves an anchor.
`flui-layer`'s `tests/splice.rs` holds the copy to a recording of the same entries.

### A render object that changed alone is painted alone

**Rule ([ADR-0642](../../docs/adr/ADR-0642-a-render-object-that-changed-is-painted-alone-and-its-chunks-are-replaced-in-place.md)):**
before a queued boundary is walked, `PipelineOwner::paint_in_place` (`pipeline/owner/paint/in_place.rs`) looks at the
render objects marked in it. For each it walks the innermost settled stretch over the highest one that changed itself,
at the spot the stretch names, into a content of its own. Where that holds what stood there but for its chunks, and
the walk reports the same reach, the boundary is published with those chunks replaced (`SceneWriter::with_chunks`)
and the marks above are cleared. Where only the reach is another, the part around it is tried, up to eight of them.
Otherwise the boundary is walked, and the walk takes over each part painted until
then (`adopt_part`), whose marks stand until it does. The content of a frame whose root is no boundary is patched as a
boundary's.

**What breaks it:** a mark that is set and not listed (`PaintQueue::list_mark`; `DirtyTracker` is the only caller),
which leaves a change out of a boundary another change was painted in place for. And a fact a paint depends on that
is in no `Spot`, as for a stretch taken over.

**Tests:** `tests/painted_in_place.rs`; `random_edits::a_retained_scene_is_a_fresh_one_after_random_edits`.

### A layout begins at the changed render object and ends where a size stays

**Rule ([ADR-0643](../../docs/adr/ADR-0643-a-layout-begins-at-the-changed-node-and-ends-where-a-size-stays.md)):**
before a batch lays out its relayout boundaries, `PipelineOwner::lay_out_from_origins`
(`pipeline/owner/layout_from_origins.rs`) lays out each render object that asked for a layout (`LayoutOrigins`)
alone, under the constraints it holds. Where its size comes out as it was, the layout marks above it are cleared and the
batch passes the boundary by; where it does not, its parent is next.

**What breaks it:** something a parent's layout takes from a child that is neither its size nor one of the three
that leave a flag on each box they went through: a line (`RenderFlags::LINE_READ`), an intrinsic or dry answer
(`RenderFlags::ANSWER_TAKEN`) and an earlier of two sizes (`RenderFlags::SIZED_AGAIN`). A new kind of read needs
its own. So does a new way to queue a boundary with no mark below it: it calls `LayoutOrigins::give_up`.

**Tests:** `tests/layout_from_origins.rs`.

### What a node scrolls is painted in a space that moves

**Rule ([ADR-0622](../../docs/adr/ADR-0622-a-viewport-paints-what-it-scrolls-in-a-space-that-moves-so-a-scroll-changes-one-layer.md)):**
`PaintContext::in_moved_space(by, f)` puts one `TransformLayer` around what `f` paints and records everything
in it less `by`. So a child moved by what the space moved by stands where it stood, and its stretch or its slot
is kept. A walk that keeps a place, a reach or a cull of its own carries it over the edge of the space:
`Standing::in_moved_space` (origin, layer space, anchor), `ScopeReach::Moved` and `Cull::moved_by`. Whatever is
read in the window's coordinates, a hit test, a box, a semantics rect, is answered from layout and knows nothing
of the space.

`paint_child_in_own_space` is the same for one child: the space is moved by the place of the child, which stands at
its origin. So the place is in no recording, and the walk keeps a stretch of the child though it has no siblings.
What two spaces add up to comes back within a rounding, so a layer space and a cull are compared by `stands_at`.

`in_scrolled_space` is a moved space the raster side moves on by a track (ADR-0639). Its reach is that of its content
along the whole track, and its cull is asked about each place of it, so what comes into the clips later is recorded
now. A child in its own space there has the layer that holds it back, a repaint boundary too.

**What breaks it:** a value a paint reads that is not carried over the edge. It shows as a picture that differs
between a space and none.

**Tests:** `tests/moved_space.rs`, `tests/scrolled_space.rs`.

### A transform patch may reuse a recorded origin only because layout forces a repaint

**Rule:** `layer_patch` rebuilds a node's effect layers at the `origin`
recorded in the boundary's `BoundaryRecord` when its content was painted, not a live one. An `OpacityLayer` is
position-independent (always `Offset::ZERO`), so an alpha patch is correct
wherever the node sits. A `TransformLayer` is **conjugated by** that origin, so a
transform patch is correct only while the recorded origin still matches the
node's live accumulated position.

**Why that holds:** the `mark_needs_layout` flag walk sets `NEEDS_LAYOUT` on
every ancestor up to the relayout boundary, so a flagged node cannot take the
constraints-cache short-circuit. The layout begins at that boundary or at a node
below it (ADR-0643), and no node outside what it lays out moves. An enclosing
repaint boundary it lays out is recorded as having laid out
(`pipeline/owner/layout.rs`); where the layout begins below the boundary that owns
the record, the paint mark of the node it begins at walks up to it. Either
route enqueues `Repaint`, which upgrades the `LayerUpdate` entry the setter
queued (`PaintQueue::enqueue` never downgrades). So any same-frame layout
change inside a boundary, anything that could move the node, reaches it one
way or the other, and the patch path is simply unreachable with a stale
origin.

**Accepted trade-off:** this is a coupling between two subsystems that is stated
nowhere in the code they connect. An optimisation that decouples "the boundary
moved" from "the boundary is marked needing paint" — a plausible future change to
that `mark_needs_paint` loop — silently makes transform patches render about the
wrong point. **Unasserted:** no test pins this; a test for it fails with the layer
count and discriminant right and the translation column wrong when the loop body
is replaced with a no-op.

**A patch that panics sends the boundary to a repaint without its target.**
A structural shape mismatch is refused by `layer_patch` returning `None`, falling back to
a repaint, and so is a panic while rebuilding a target's own effect layers (inside
`paint_effects`, or the walk's resolution of a `PaintClip::PathTarget` it reports): the target is
caught into the pass's caught set and reported at the `LayerUpdate` site, and the repaint finds
it caught and fills its box without calling its `paint_effects` again, while every other target
of the update is painted with its current effects and its flag is consumed (ADR-0478 §2,
`a_layer_update_panic_repaints_the_boundary_without_the_node` in `tests/paint_panic.rs`).

The recorded-origin invariant above holds through a clip patch as well as a
transform one. **Unasserted:** no test pins this. The two differ in one
respect worth being precise about: a
clip rect is *translated* by the recorded origin (`clip_layer`, same file),
never conjugated by it the way a transform matrix is — but a stale origin is
exactly as wrong for a translation as for a conjugation, so the same
same-frame-layout-marks-the-boundary-needing-paint argument covers both. No
shipped clip producer routes an update-only commit through `paint_effects`'s
`clip` field yet (see trade-off 1 above), so the oracle drives a test double
that reports `COMPOSITED_LAYER_UPDATE` for a rect change on purpose, to
exercise the arm at all.

### A published content holds no GPU resource, so device loss cannot strand one

**Rule:** #536 asks that "detach, reattach, and device-loss paths reject stale
handles". The detach and reattach halves apply; the device-loss half does not,
and the reason is worth recording so it is not re-litigated.

**Choice:** nothing to do. The criterion assumes a layer that owns a GPU
resource, which would need handles, ref-counting and explicit disposal. FLUI's `Layer`
is a pure value: a texture draw holds a plain id into the
engine's own registries, and `PictureLayer` holds an `Arc<DisplayList>` whose
image commands hold `Arc<Vec<u8>>` RGBA bytes. A boundary's `BoundaryContent`
is therefore CPU data end to end.

A device loss destroys GPU state inside `flui-engine`, which rebuilds it from
the scene the runtime publishes — the contents a clean boundary keeps are the
contents a repaint would have produced. There is no handle to reject.

**Accepted trade-off:** if a layer variant ever comes to own a GPU resource
directly, this stops holding and published contents would need invalidating on
device loss. The property is not enforced by anything today beyond the layer types
themselves.

### A clean boundary keeps its published content and emits no operation

**Rule:** a repaint boundary is published as its own scene node with a
`flui_layer::BoundaryContent`; a boundary that is not queued for paint keeps the
content its node holds (the same `Arc`) and the patch names it with no
operation, one that only moved emits `Place`, and a repainted one emits
`Publish`. The scene owner computes damage at apply time as the footprint of the
patch's operations (ADR-0304 §7, §8), so something has to vouch that a boundary
with no operation has unchanged pixels.

**Choice:** the paint walk does, on the fact the paint queue already carries
(absence from the queue means unchanged content). A boundary that has a
`BoundaryRecord`, is not stale and is absent from the FULL queue is left as its
record holds it; a composited-layer update republishes its content with the
node's effects rebuilt, and a repaint paints it afresh into the same node. A
queued boundary is painted alone only when its immediate parent does not repaint
this frame (`PipelineOwner::way_to`); otherwise its parent's repaint paints it at
its slot. Under a content further up that repaints, or one that moved with the node
above it out of a boundary the tree lost, it is served after those repaints, where
they placed it, if they did
(`a_boundary_marked_below_one_that_moves_is_painted_where_it_lands`). A boundary
nested in a repainted one that is itself clean keeps its content too. A root that is
a repaint boundary is published like any other. Paint only stages the patch: the caller
applies it and reports the applied version with
`scene_applied`, and a pass that unwinds applies no patch and leaves the
presented version alone.

A pass with no root to walk (the root removed, or `root_id` naming a node no
longer in the tree) retires the owner's scene: it forgets every record and
stages a patch that retires each node of the owner's lineage the scene still
holds, the nodes of records an earlier pass dropped and never replaced (a new
pixel ratio or an unapplied patch, then a pass that unwound) included, and the
caller composes the scene's root around no frame (`retire_scene_without_root`
in `src/pipeline/owner/paint/records.rs`). Once that patch is reported applied
the owner holds nothing of the scene, so a later frame with no root stages
nothing, and the root's return repaints from scratch.

**Why not pointer identity of the pictures:** a boundary re-records its pictures
whenever it repaints, and it can repaint without its content changing (its record
was dropped as stale, so the frame descends into it again). Their `Arc`s change
on such a frame, so `Arc::ptr_eq` would report the boundary changed; the
operations the patch carries are the claim, not the pictures. A boundary kept
because only something nested in it repainted keeps its content
(`an_outer_boundary_keeps_its_content_when_a_nested_one_repaints`).

**Accepted trade-off:** a clean node that paints differently breaks this rule
exactly as it breaks any retained output. A boundary holding a follower is kept
like any other (`a_boundary_holding_a_follower_keeps_its_content`).

**Tests:** `tests/boundary_contents.rs` pins `a_clean_boundary_keeps_its_content`,
`a_clean_boundary_emits_no_operation`, `a_repainted_boundary_republishes`,
`an_outer_boundary_keeps_its_content_when_a_nested_one_repaints`,
`a_layer_update_republishes`,
`root_keeps_its_content_when_only_a_nested_boundary_is_dirty`,
`pipeline_frames_diff_to_the_changed_boundary_rect` and
`a_paint_pass_that_unwinds_applies_no_patch_and_keeps_the_presented_version`;
`tests/retained_boundary_layers.rs` pins `a_removed_root_takes_its_scene_with_it`,
`a_removed_root_retires_the_scene_a_pass_that_unwound_left_unrecorded` and
`a_frame_without_a_root_forgets_the_scene_it_cannot_paint`.

### Paint reports the offset to the nearest paint anchor

**Rule:** paint is sans-IO, so a render object cannot walk up to an ancestor,
yet some painters must agree on one coordinate space across separate nodes:
every skeleton under a shimmer draws its window of the same band.

**Choice:** a render object declares itself an anchor
(`RenderObject::is_paint_anchor`), and the paint walk carries an `AnchorFrame`
down with the origin: where the current layer space's origin sits in the
nearest anchor's coordinates, and the anchor's size. Inline children share the
frame; a repaint boundary rebases it to its own origin, so the offset
`PaintContext::paint_anchor` reports is the same whether or not a boundary (a list
item's, say) stands between the node and the anchor. Transforms are not
applied: the offset lives in the anchor's untransformed paint space, and a
transform in between moves the node and what it draws together.

**Why not a gradient-origin layer:** a layer the anchor pushes would make the
composer, not the painter, resolve the gradient, which no layer type expresses
today and which would split one fill across two recording sites. The walk
already accumulates exactly this offset for the recorder's origin.

**Accepted trade-off:** a boundary kept without repainting keeps what its
nodes recorded, so an anchor-relative painter is current on the frames it
repaints. Its users animate (a shimmer repaints its skeletons every tick) and
paint position-independently when still (a flat fill).
Tests: `harness_skeleton_band_spans_its_paint_anchor` in `flui-objects`
(a skeleton behind a repaint boundary reads the same band).

### Layout marks semantics once per walk, at the dirty root

**Rule:** every node that lays out re-publishes its semantics geometry, which is
what makes a scroll update the accessibility tree at all: a viewport's offset listener requests
layout and nothing else.

**Choice:** the same guarantee, marked **once per layout walk on the dirty root**
(`layout_dirty_root`) rather than once per laid-out node.

**Alternatives considered:** recording every laid-out node in the arena and marking each, which
is the literal reading. It is rejected on two counts. It is redundant: the semantics walk
describes the marked root again and keeps of its subtree only what was not laid out since, or was and stands,
which each node's layout generation says ([ADR-0483](../../docs/adr/ADR-0483-an-unchanged-subtree-keeps-its-semantics-nodes-and-a-move-is-its-containers-transform.md) §2).
And it is expensive in a way that is easy to miss: each `mark_needs_semantics` delivers
the visual-update wake, whose production callback asks the platform to redraw, so an N-node
relayout would cost N redraw requests.

**Trade-off accepted:** one unconditional call per layout walk. `mark_needs_semantics` is a
no-op while semantics is disabled, so a session with no accessibility client attached pays one
predictable branch. A relayout describes again every node that laid out, even where its own
geometry did not move.

**Test.** `a_child_laid_out_again_is_described_again` (`tests/kept_semantics.rs`): a layout that
marks nothing but itself is published in its frame.

### The hit-test path is driver-owned; the protocol carries no result accumulator

**Choice:** a hit-test context lends no result to write into: no `ctx.result()`, `result_mut()`,
`add_hit(entry)` or `add_self(id)`. The driver
(`PipelineOwner`'s hit-test walk) owns the path and builds each entry from the node's own
`RenderId`. A render object says it was hit by returning `true`, or calls
`ctx.register_self_hit_entry()` to appear in the path without blocking what is behind it.

**The alternative shape:** a result accumulator passed to `hit_test`, where each render object
adds its own entry.

**Why the driver-owned path is better, in checkable terms:**

1. **A render object cannot get the id wrong**, because it never supplies one. An API that takes
   the node as an argument makes passing the wrong one, or adding twice, expressible and silent.
2. **There is one writer, not N.** The driver knows the node, its transform and its position in
   the walk, so the entry is assembled once from state that cannot disagree with itself. The
   accumulator was the second writer, and — this is the finding that produced the deletion — it
   was *unread*: `add_self` compiled, ran, and did nothing, because nothing downstream consumed
   the protocol-level result (issue #844).
3. **The trap is gone rather than documented.** The broken call was the discoverable one: it took
   the id you were holding and read like the box-side API. Deleting it makes the wrong call
   impossible instead of warned against.

**Alternatives:**
- *Wire the accumulator so the driver bridge reads it* — the honest alternative, and the one to
  take if a consumer ever appears (a sliver assembling its own path). Rejected now for having no
  consumer: wiring a second writer into the hit path to serve nothing would add exactly the
  disagreement point item 2 removes.
- *Keep the API and document the trap* — rejected; the deleted method's own module already
  documented it in passing ("dead in production") and that stopped nobody.

**Replacement coverage:** `register_self_hit_entry` is exercised end-to-end by
`the_window_shows_the_cursor_of_the_region_under_the_mouse` (`crates/flui-testing/tests/window_services.rs`):
`RenderMouseRegion` enters the hit path only through it, and the test asserts the hovered region's
cursor reaches the window. A test that asserted a write landed in a structure nobody read could not fail
for a reason a user would notice, so none exists.

### A parent whose children stay in their sizes searches their rects

**Rule:** [ADR-0440](../../docs/adr/ADR-0440-a-parent-whose-children-stay-in-their-sizes-finds-the-hit-child-by-searching-their-laid-out-rects.md).
A box type that is hit only inside its laid-out size declares `RenderBox::HIT_TEST_STAYS_IN_SIZE`.
The walk holds it to that before it asks anything of the node: a position outside the size misses,
and a debug build asserts the node has no hit-test transform, follower shift or expanded area.
`LentChildren::commit_placement` records on the parent whether every child it shows
declares (`RenderFlags::CHILDREN_STAY_IN_SIZE`); while that holds and the parent is not marked for
layout, the walk lends its hit-test context the children's committed rects (`ChildRects`, through
`RenderObject::hit_test_raw_with_child_rects`), and
`BoxHitTestContext::hit_test_children_in_sequence(axis)` finds the child under the position by a
binary search and enters only it. Without the rects it tests every child from the last, so a parent
that calls it gets the same hits either way.

**Why the walk enforces it:** a parent that skips children relies on a promise about each child's
`hit_test`, which the compiler cannot check. The gate makes a broken promise a miss outside the
size, the one place the search assumes nothing is hit, instead of a wrong child elsewhere.

**Pinned:** `a_node_that_stays_in_its_size_is_not_hit_outside_it`,
`a_declaring_node_with_a_hit_transform_is_a_debug_assertion` and
`a_hit_test_counts_the_nodes_it_enters` (`tests/hit_test_pipeline.rs`); the flex rows of
`crates/flui-objects/tests/harness/flex_hit.rs`, which compare the search with the scan in 864
configurations, and pin the flag cleared by a layout that places a child that does not declare and
the debug assertion against children searched out of sequence.

### Lazy-sliver scroll correction keeps the first visible item stationary

**Rule:** [ADR-0051](../../docs/adr/ADR-0051-anchor-stationary-scroll-correction.md), [ADR-0417](../../docs/adr/ADR-0417-a-structural-edit-is-corrected-by-the-measured-move-of-the-shown-row.md).

**Choice:** `Virtualizer::set_measured` / `adapt_default_estimate` report the offset delta of the anchor (the first visible item) whenever an extent above it changes; the consumer sliver accumulates the deltas and emits them as `SliverGeometry::scroll_offset_correction` at the end of the pass, in either scroll direction. The viewport applies the correction and re-runs layout in the same pass, so the anchor never moves on screen. For structural edits (`Virtualizer::splice`), `splice` keeps its anchor argument and returns `SplicedAnchor` with the index-level offset shift (`a_splices_anchor_correction_shifts_the_anchored_item_to_its_post_splice_offset`), while slivers such as `RenderTreeSliver` do not sum splice corrections: a part-hidden or animated block hides part of its extent, so `AnswerSettlement` (`crates/flui-objects/src/sliver/answer_settlement.rs`) measures the move of the shown row directly on the laid-out rows (ADR-0417 §1).

**Alternatives:** retaining each resident child's stale layout offset, walking forward from the first retained child with current sizes, and correcting only at a boundary — growth of a retained-but-invisible child then shifts visible content. ADR-0003's original consumer note additionally withheld corrections during a backward scroll; measured on the pinned scene it changed nothing and, where it can act, it is a one-frame anchor drift.

**Accepted trade-off:** the pinned 'inaccurate scroll offset' windows differ from a boundary-only correction by exactly the growth it shows as a jump (192 px in that scene); the pinned test stays `#[ignore]`d as the statement of the declined behaviour and a FLUI test stands beside it. Items above a jump that were never resident stay hinted until they enter the band (O(band) layout, ADR-0003), where an O(distance) walk would be exact.

**A stand-in is never a measured extent** ([ADR-0054](../../docs/adr/ADR-0054-the-viewport-commits-one-result.md), implementation notes). `SliverLayoutContext::measure_box_child` answers `BoxChildSize::Measured` when the child's own layout ran and `BoxChildSize::StandIn` when the walk substituted the value (a failed layout, a poisoned node's stand-in, an empty slot); the poison registry decides which (`LayoutPoison::serves_stand_in`), before the call, because a poisoned node's stand-in is served with no failure recorded. A consumer that records extents (`RenderSliverList`'s band walk) records only `Measured`, so a broken item keeps its previous extent or its estimate and the anchor correction never sees the stand-in. Classifying by the degradation count instead would also reject a healthy resident laid out over a failed descendant.

### An edit of the render tree marks its own work

**Rule:** an edit and the dirty marks it owes are one operation, so no caller can make the
first and forget the second.

**Choice:** `PipelineOwner` never lends `&mut RenderTree` outside the crate, and every
`RenderTree` and `RenderNode` mutator is crate-private. Code above it edits through the owner
([`src/pipeline/owner/tree_edit.rs`](src/pipeline/owner/tree_edit.rs)):
`set_render_children` and the batch `edit_render_children` mark each parent whose list changed
(membership for layout and semantics; a pure reorder in a batch for layout),
`update_render_object` applies the `RenderUpdateImpact` its closure returns to the node, and
`update_parent_data` applies it to the node's render parent, the reader of parent data;
`render_object` reads a typed render object. A test that needs a state no owner operation
builds (a one-sided child edge, a stale child id, flags cleared behind the queues, a bare
`RenderTree`) uses the `testing::raw_tree` kit, whose functions say so in their names.

**Alternatives:** a public `render_tree_mut` with a documented "then call
`apply_render_update_impact`" convention, the form this replaces: each caller in `flui-view`
re-derived which nodes to mark, and the batch child sync and the single-parent sync marked
differently by hand.

### A hit test is asked again only when what it reads has moved

**Rule:** a pointer that has not moved is hit-tested again after a frame only when the tree it
reads could answer differently.

**Choice:** `PipelineOwner::hit_revision(at)` names what a hit test reads, as one
`flui_interaction::pointer::HitRevision`: the render tree's own count, which every exclusive
borrow of its slab moves, plus the owner's count, which a root change, a committed paint pass
and an applied scene (the transforms a follower and a track read) move. It is `None` while a
track still moves at `at`, so a revision is never reused for an answer that time alone changes;
a presentation that cannot read its tree refreshes with none.
`MouseTracker::refresh_devices` skips its probes under the revision of the last refresh that
probed. A render object whose hit test reads state kept outside the tree marks layout or paint
when that state changes (`RenderBox::hit_test`).
`the_hit_revision_moves_only_with_what_a_hit_test_reads` pins each count;
`a_refresh_under_its_last_revision_probes_nobody` and its siblings in
`flui-interaction`'s `tests/mouse_tracking.rs` pin the skip.

**Alternatives:** probing every device after every frame, the form this replaces, which made an
idle frame walk the tree once per resting pointer; and a count kept by each render object,
which every reader of the path would have had to sum and every new kind of hit state to join.

### Render-tree storage uses a `NodeSlab` with sealed `RenderId` keys

**Rule:** state only the owner thread touches is not shared through `Arc<Mutex<_>>` trees (`AGENTS.md`, "Current forms"); a tree is an arena addressed by generational ids ([ADR-0252](../../docs/adr/ADR-0252-layout-walk-leases-nodes-on-demand.md); ID offset and generation rules in [`docs/architecture.md`](../../docs/architecture.md)).

**Choice:** `RenderTree` stores its nodes in a `NodeSlab` (`storage/node_slab.rs`), a `PagedVec` of slots with a free list: it grows by a page of 256 slots, so the tree holds less than a page of empty room and copies no node to grow, where a doubled `Vec` holds up to as much room again. Each slot carries the count of its occupant as a 4-byte `Option<Count>` (`None` while it has none), an in-flight bit and the parent link, its only copy, outside the `UnsafeCell` that holds the node, and the `SealedGenSlots` ledger beside the slots mints the counts under the seal the tree leased when it was built (ADR-0313, ADR-0565); a layout walk takes one `TreeLease` and acquires nodes on demand. The slab mints every `RenderId`: emptying a slot commits the ledger's step, and a slot at its last count retires instead of issuing one again, so a stale id misses instead of naming a later occupant: an id resolves through `SealedGenSlots::holds` only while its slot's header holds the count the id carries under the ledger's seal, one compare, so an id of another owner, or a fixture id, misses too, at an empty slot as well. The owner keeps what it holds of an argument (the root slot, a removal batch's parent, a teardown's members) as a `ResolvedId`, which only the tree's resolve makes. Removal takes the nodes out before any destructor runs, so a destructor that panics finds the tree and the owner already committed. The slab is reached from one strong root (`PipelineOwner::root_id`) and every other node is reached by walking child IDs in `NodeLinks`.

**Alternatives:** a graph of references with direct child pointers on every render object would need `Arc<RwLock<RenderObject>>` or `Rc<RefCell<RenderObject>>` for parent/child cycles. `typed-arena::Arena` cannot delete individual entries, which the element reconciler needs.

**Accepted trade-off:** one extra indirection (slab lookup) on the tree-walk hot path, paid back by O(1) insert/delete, deterministic ID stability across mutations, and no `Arc<Mutex<>>` cycles. The same pattern is used by `flui-view`'s `ElementTree`.

### `RenderEntry<P>` owns the render object by value (no lock, no interior mutability)

**Rule:** the frame path is synchronous: no lock on per-node render state touched in `perform_layout` / `paint` (`AGENTS.md`, "Design stance"), so no `RwLock<Box<dyn RenderObject<P>>>`.

**Choice:** `RenderEntry<P>::render_object` is a plain `Box<dyn RenderObject<P>>` (see [`src/storage/entry.rs`](src/storage/entry.rs)). Mutable access goes through `&mut self`, which only the owner obtains, from the `RenderTree` it holds; code outside the crate edits a node through the owner's operations (`PipelineOwner::update_render_object`, `update_parent_data`), which apply the impact the edit reports. Re-entrant access from a parent to a child during layout goes through the `SubtreeArena` disjoint-borrow substrate (the underlying `unsafe` is local and disjoint-keys-invariant, see [Thread safety](#thread-safety)). Debug-build re-entrancy checks live in `PipelineOwner::is_laying_out` / `is_painting` (see [`src/pipeline/owner.rs`](src/pipeline/owner.rs)).

**Alternatives considered:**
- `OnceCell<Box<dyn>>` — rejected. `OnceCell::get()` returns `&T`; the trait still has `&mut self` methods that need mutation, so the lock would have to come back under another name.
- Arity-keyed enum dispatch — rejected. The trait is open-set via the blanket `impl<T: RenderBox + Inspect> RenderObject<P> for T` (see [`src/traits/render_box.rs`](src/traits/render_box.rs)). Closing it to a known enum would force every user-defined render object into a derive-macro discipline and break the widget extensibility story.
- `RenderObjectId` indirection (render object lives in a separate slab keyed by ID) — considered. Adds one extra indirection per access and doubles the lifecycle invariants (insert/delete across two slabs). Equivalent soundness-wise but more moving parts than necessary.
- Inner-mutability split (immutable `Arc<dyn>` config + all mutation moved to `RenderState`) — considered. Largest API change of all the options; would force every concrete render object in `flui-objects` to be refactored.

**Accepted trade-off:** the layout and update paths must hold `&mut RenderTree` for the duration of the phase. Multi-child layout requires the `get_many_mut` primitive. The borrow checker, not a lock, enforces single-writer-per-frame — single-threaded with debug asserts.

### A render object cannot set its own repaint-boundary bit; it lives on `RenderState::flags`

**Rule:** no lock on per-node render storage touched during paint; the bookkeeping layer (`RenderState<P>`), not the user-implementable trait surface, holds state bits ("compile-time over runtime").

**Choice:** `RenderFlags::WAS_REPAINT_BOUNDARY` (bit 10, [`src/storage/flags.rs`](src/storage/flags.rs)) records whether the node was a repaint boundary in its last paint. The crate-private `RenderNode::set_was_repaint_boundary` writes it, and `RenderState<P>::was_repaint_boundary` reads it. The paint phase (`enter_node` in [`src/pipeline/owner/paint/node.rs`](src/pipeline/owner/paint/node.rs), run by a paint and by a measure) writes the bit through `state().flags()`, a `RenderFlagsCell`, so it never takes the trait object. `RenderObject` has no `set_was_repaint_boundary` method.

**Alternatives:** a trait method needs `&mut` access to the trait object during paint to flip one bool — rejected. A per-tree side table — rejected, it would be a second source of truth for state already kept on `RenderState<P>`.

**Accepted trade-off:** a render object cannot override how the bit is written. The flag's owner is framework code, not user code.

### `RenderTree` is `!Sync` without an `unsafe impl`

**Rule:** a value crosses a thread because the compiler proves it may; no new `unsafe impl Send` or `Sync` is written (ADR-0323 §3; `AGENTS.md`, "Rules a reader holds").

**Choice:** `RenderTree` has no `unsafe impl Send` or `Sync` ([`src/storage/tree.rs`](src/storage/tree.rs)). It is `!Send + !Sync` by auto-derivation: `RenderEntry<P>` holds `Box<dyn RenderObject<P>>`, and `RenderObject` carries no `Send` or `Sync` supertrait (ADR-0027 §9), so a tree stays on its presentation's thread. `assert_not_impl_any!(RenderTree: Send, Sync)` in `src/storage/tree.rs` pins it.

**Alternatives:** an `unsafe impl` asserting the tree may move across threads — rejected: with no lock inside the nodes there is nothing for it to protect, and the soundness comment would be a cost carried for no use.

**Accepted trade-off:** a tree cannot be handed to another thread; cross-thread requests go through `RenderInvalidationHandle`.

### Third-party trait calls are caught; layout returns `RenderResult<()>`, paint contains

**Rule:** a render object that panics inside `perform_layout` or `paint` fails that node only.
A layout panic is reported as `RenderError::Poisoned { render_object }` and the node is served a
stand-in; a paint panic leaves the node out of its frame, which is still presented, and is
reported through `PipelineOwner::take_paint_panics` (ADR-0478).

**Choice:** every third-party trait call site runs its call under a catch, so a panicking render
object never aborts the process. Specifically:

- `RenderEntry::layout` ([`src/storage/entry.rs`](src/storage/entry.rs)) wraps `render_object.perform_layout_raw(...)` and returns `RenderResult<P::Geometry>`. On the panic path, state is left untouched (`NEEDS_LAYOUT` stays set) so the next frame can retry. The retry is not unbounded: the pipeline counts consecutive layout failures per node and poisons nodes that fail structurally or exhaust the budget ([`src/pipeline/owner/poison.rs`](src/pipeline/owner/poison.rs)); a poisoned node is skipped in later walks until `mark_needs_layout` freshly invalidates it or `PipelineOwner::reassemble`, which lifts every node's poison after a hot reload, runs. A dirty root that fails ends its pass, not its batch: the relayout roots after it go back to the queue, and so does the root itself while it has budget left, so the retry of the failed frame lays them out and attempts the root again (`a_failed_dirty_root_keeps_the_rest_of_its_batch`). What a reader can tell apart afterwards, and where: a poisoned node that once committed keeps that geometry, `RenderNode::geometry_box()` is `Some(last committed)`, while one that never succeeded reads `None` and is served as `Size::ZERO`; the parent that consumed the stand-in carries `RenderNode::geometry_degraded()`; and the node's own layout-call counter shows the poison skipped the re-attempt. Pinned by `a_poisoned_leaf_stands_in_with_its_last_committed_size_not_zero` (`tests/layout_poison.rs`), whose doc states the two mutations that turn it red. The never-committed half (`None`, served as `Size::ZERO`): **Unasserted:** no test pins this.
- A node whose picture is that of its children (`RenderObject::only_holds_children`, which a configuration answers from the hooks it names) records its children with no call of the object. `PipelineOwner::record_node` ([`src/pipeline/owner/paint/node.rs`](src/pipeline/owner/paint/node.rs)), which a paint and a measure of a hidden subtree share, runs `render_node.paint_raw(&mut recorder, text, ...)` (the fragment recorder and the node's text source) together with the node's own effect-layer build, `own_effect_layers` of what `render_node.paint_effects()` answers, under ONE `flui_foundation::panic::catch`. Both run only after the three return gates of `enter_node` in the same file (`skip_paint`, `needs_layout`, the sliver visibility cull): a gated-out node never builds a `PaintEffects` descriptor it will not use. Building it there matters: reached outside those gates, a node whose `needs_layout` flag is still set carries stale geometry, its last committed size, or `Size::ZERO` if it has never been laid out, so its descriptor would be built against a size this pass never computed. A panic in either half, the node's own `paint_effects`, or the walk's resolution of a `PaintClip::PathTarget` inside `own_effect_layers`'s clip arm, clears the node's effects, hands what its recorder held to the scene's owner (it drops once the pipeline is free), records the node in the pass's caught set and paints its hole: its box filled with `error_fill`, no effects, an empty child order, so its subtree is out of the picture, the input regions and the semantics; the hit walk hands a node in `PaintPoison` no child. A panic in a measure is caught the same way, except of a painter that had read its commands back, which the paint that follows calls again (ADR-0490 §4). The walk returns no error.
- `PipelineOwner::layer_patch` ([`src/pipeline/owner/paint/layer_updates.rs`](src/pipeline/owner/paint/layer_updates.rs)), the composited-layer-update patch arm, runs the same `own_effect_layers` rebuild of what `node.paint_effects()` answers, once per target being patched into a published boundary's content, under its own catch. A panic records the target in the caught set at the `LayerUpdate` site and answers `None`, as a structural shape mismatch does: the boundary repaints, and the repaint finds the target caught and fills its box without asking its paint again.
- `PipelineOwner::reassemble` ([`src/pipeline/owner/reassemble.rs`](src/pipeline/owner/reassemble.rs)) runs what it does not own under one `FirstPanic`: the host's wake each mark delivers, each object's `reassemble` hook, which runs after every node has its marks, its cleared layout cache and its lifted poisons, and the subscriber of its event. One that panics keeps no node from its marks and no later hook from running, and the first panic is raised when the last of them has returned: a reload has no frame to discard and no `RenderResult` to return, so the panic is not turned into `Poisoned` (`a_panicking_reassemble_hook_leaves_every_node_reassembled`, `a_reassemble_reaches_every_node_when_a_wake_or_a_hook_panics`, `a_reassemble_with_semantics_on_reaches_every_node_when_its_wake_panics`). That holds for one owner's tree: the runtime's loop over its presentations stops at the first that raises.

The phase entry points (`run_layout` / `run_paint` / `run_semantics`) return `RenderResult<()>`; `run_paint`'s error is a pipeline error (paint before layout), never a render object's panic. `PipelineOwner::run_frame(&mut self, writer)` runs every pass on the owner in place and answers whether it painted, or the first phase's error with its path in the tree; `PipelineCell::run_frame` and `PipelineCell::run_layout` do the same for an owner in a cell. The owner never leaves its slot, so it is the same owner on every exit, a panic included; see the next rule.

A paint panic poisons the node in the owner's `PaintPoison` table ([`src/pipeline/owner/paint_poison.rs`](src/pipeline/owner/paint_poison.rs)), which only the paint pass writes, when the pass commits its caught set. A poisoned node is painted again only on its own invalidation: its paint mark (`PAINT_CHANGED`), a layout this pass, or a composited-layer update of its own; a descendant's mark, which sets `NEEDS_PAINT` on every node up to the boundary, and a sibling's repaint of the shared boundary replay its hole. A paint that succeeds lifts the poison, and so do eviction and `PipelineOwner::reassemble`. The node's flags are taken before the skip, so its next mark is not refused as already pending; a measure of a subtree out of view stops before it enters a poisoned node, so the paint after it finds them (`a_poisoned_row_is_painted_not_measured`, `tests/measured_children.rs`). A node is reported once per streak of panics, entering the table, into a queue of at most `PAINT_PANIC_REPORT_BOUND` reports the owner keeps until `take_paint_panics`; the rest are counted as `unreported`. Pinned by `tests/paint_panic.rs` (`a_poisoned_node_retries_on_each_own_invalidation`, `a_descendants_mark_does_not_retry_a_poisoned_node`, `a_node_marked_every_frame_reports_its_panic_once`, `paint_panic_reports_are_bounded_per_take` and their neighbours).

`Inspect::kind(&self) -> &'static str`, the supertrait of every render object, is the static identifier embedded in `RenderError::Poisoned` and `PaintPanic`; `RenderNode::kind` forwards it. A type that does not override it gets the last path segment of `core::any::type_name::<Self>()`.

**Alternatives:**

- **Process-wide `panic::set_hook`** -- rejected, leaks pipeline concerns into global process state and can't differentiate phase-of-origin.
- **Cache `kind` on `RenderEntry<P>` at insertion** -- considered. Would avoid one vtable dispatch per error case. Not adopted because the dispatch happens only on the failure path (cold by definition), and the cache adds a `&'static str` field that pollutes every `RenderEntry<P>` in the common case.
- **Return the owner beside the error** -- rejected, awkward to compose; a frame borrows its owner, so the error alone comes back.
- **Discard the whole frame on a paint panic** -- the rule before ADR-0478: a node stuck panicking blocked every frame of its window. Rejected there for the hole and the report.

**Accepted trade-off:** the render object's internal state may be torn after a panic; the pipeline treats the node as poisoned and lets the caller drop or replace it. Process-level safety is preserved; the render tree itself is not corrupted.

### A render object describes its configuration and its layout apart

**Rule:** what a render object writes in `Inspect::inspect` is its configuration: what the
view that built it set, which no layout changes. What its layout computes and keeps beyond
its geometry (a count of children laid out, a pending scroll correction, an overflow) it
writes in `RenderBox::inspect_layout` or `RenderSliver::inspect_layout`, and
`RenderInspect::facts` reports it as a fact of the node, once a layout committed a geometry,
after the facts the tree writes itself (protocol, constraints, size or geometry, offset, dirty
flags). A viewport's scroll offset is neither: the position owns it and moves it between
layouts, and each sliver's constraints carry the offset its last layout used.

**Choice:** a provided method on each protocol trait, which the blanket `RenderObject` impls
forward, so a type that computes nothing beyond its geometry writes nothing. A frame record of
the configuration stays put under a layout, and a record of the layout holds all of it
(ADR-0406 §1). The method runs the object's code, so it comes last among the facts, and the
snapshot contains the tree's facts and the object's `inspect` apart: a panic in it costs only
what it had not written yet.

flui-objects' harness holds every exported type to this: its configuration is the same before
its first layout, after it and after a layout under other constraints
(`a_layout_leaves_the_configuration_as_it_was`), and each value a type's layout computes is
in the `Layout` record and not in the `Configuration` record
(`what_a_layout_computes_is_a_fact_of_the_node`).

The parent data a parent-data view writes on a child (a flex factor, a stack inset, a table
cell's alignment) is the child's configuration too: `ParentData::inspect` writes what the view
set as fields named `parent.<name>`, nothing it left unset, and the node's description adds them
after the object's own, each contained apart, so a panic describing the object keeps the
parent data (`a_panic_describing_a_child_keeps_what_its_parent_data_view_set`). The offset in
the same parent data is the parent's layout output and stays the node's `offset` fact, and a
list child's index is its slot, which no view sets, so neither is written. So a child given
another flex factor moves the `Configuration` record
(`a_parent_data_view_s_setting_is_in_the_configuration_record`). The render-object
harness writes its `ParentDataSeed` on the node at mount through
`PipelineOwner::update_parent_data`, as a view does, so what it seeds is what the record reads.

**Alternatives:** an `#[inspect(layout)]` mark on a field of the derive, which marks only what
a derive writes and leaves a hand-written `inspect` unmarked; one list in the manner of
Flutter's `debugFillProperties`, where `RenderObject` and `RenderBox` add `constraints` and
`size` beside a subclass's configuration and nothing tells a diff which entries a layout
changes.

### A frame that unwinds keeps its owner

**Rule:** some user code runs outside every per-node wrapper: a `tracing` subscriber (the phase spans and events) and the visual-update wake. A panic there unwinds out of the phase. The frame does not catch it: each pass borrows the owner where it lies (`FramePass`, ADR-0399), so the unwind leaves the same owner in its slot, and a pass holds nothing of its own to restore. A pass has no `Drop` (`pass.rs` asserts `needs_drop` is false), so a pass forgotten instead of dropped leaves the owner the same way. Before the unwind leaves a phase, the phase settles its own state:

- layout leaves the phase and puts the unfinished entries of its batch back in the queue; the entry it interrupted gets the paint its new geometry owes; a walk that unwinds past the arena commits what it laid out (paint marks, poison records, the lazy hosts that stated a demand) before the panic goes on. A panic below the dirty root is caught by its parent's wrapper, so one that leaves the arena came from the root's own frame, which may not have placed its children: the root keeps `NEEDS_LAYOUT` even when a child's first poison would clear it;
- paint leaves the phase and the local paint window. A panic out of the walk, or out of the report of its staged patch, commits nothing and keeps its queue; one after the pass committed (a `tracing` event of the residue scan, a repaint mark's wake) leaves the paint-poison table, its reports and their semantics marks committed together (ADR-0478 §3). A render object's own paint panic does not unwind: the walk catches it at the node and fills the node's box;
- semantics leaves the phase, as each of its returns does;
- the frame is not counted (`frames_produced` grows only after semantics returns), and nothing marks the owner as inside a frame, so the next `run_frame` redoes what the failed one owed.

The phases commit before they call out (ADR-0287, by hand on the frame path): a relayout batch commits its paint and semantics marks with `commit_needs_paint` / `commit_node_needing_semantics` and announces them with one wake at the end. The wake goes out on every exit, an error or a panic included; when the pass already failed, that failure is the first one and a wake that panics after it is discarded (ADR-0281 §2). The poison reports of a walk run under `FirstPanic`, so a first transition is never left unreported, and a report's panic goes on only after the dirty root's own success is recorded and its paint committed. Pinned by `tests/frame_unwind.rs` (`paint_span_opens`, `paint_report`, `layout_report`, `an_error_in_the_layout_pass`, `an_error_at_a_dirty_root`, `a_panic_at_a_dirty_root`, `a_poison_report_that_panics_comes_after_the_dirty_roots_success`, and `a_pass_ended_early_leaves_the_next_frame_whole`, each failing with its part of the containment reverted) and `a_pipeline_frame_that_unwinds_keeps_its_tree_for_the_retry` (`flui-runtime`'s `ui_runtime::tests`).

**Alternatives:** moving the owner out of its slot for the frame and writing it back under `catch_unwind`, a by-value typestate per phase, copies a 4 KB owner about a dozen times a frame and needs a placeholder in the slot while it is out; a `Drop` on the pass that marks the frame aborted and restores the queues would make correctness depend on a destructor that `mem::forget` skips, so the phases settle their state themselves and no frame-in-progress flag exists to leave set.

Hit testing runs outside the frame pipeline and isolates per node instead: `PipelineOwner::hit_test` visits every node inside one `catch_unwind` (`contain_node` in [`src/pipeline/owner/hit_test.rs`](src/pipeline/owner/hit_test.rs)) covering all of its user hooks: `hit_test_transform`, the expanded area, `hit_test` itself (path clippers, flow delegates), the entry's targets. A node that panics is a miss: what its subtree added is dropped, it blocks nothing below, and its siblings and ancestors still decide. The first payload is held until the path is complete, then resumed from `hit_test`, so `result` already holds every other hit; later payloads are retained. `RenderingBinding::hit_test` (`flui-runtime`) catches that resume and returns it in `ViewHitTest::Answered`, and the runtime delivers the event to the path before reporting it. A tree whose layout is withdrawn or checked out answers `ViewHitTest::TreeBusy` rather than an empty path. Pinned by `a_panicking_hit_test_is_a_miss_and_the_first_panic_resumes_after_the_path` (`tests/hit_test_pipeline.rs`) and `a_view_hit_test_reports_a_busy_tree_and_contains_a_render_object_panic` (`flui-runtime`'s `tests/contracts/owner_input.rs`). A pointer Down that finds the tree busy is still admitted with an empty route; refusing it belongs to the gesture binding's contact admission.

### Phase ORDERING lives in the type system; one runtime COMPLETENESS gate remains

**Rule:** phase discipline enforced only by runtime debug asserts and driver convention would let a driver call the paint flush with layout work still queued; the invariant belongs in types.

**Choice:** FLUI lifts ORDERING into the type system entirely. A frame lends its owner to one phase at a time through a `FramePass<'_, Phase>` (ADR-0399): `owner.layout_pass()` starts a frame, `into_paint` and `into_semantics` hand the same borrow on, and each `run_*` is a method of its own pass only (`FramePass<Layout>::run_layout`, `FramePass<PaintPhase>::run_paint`, …), so `run_paint` cannot even be named before a pass has come through layout. An out-of-order call is error[E0599], not a runtime condition. While a pass is alive, every `&mut self` operation of the owner (`run_frame`, relocation, a root change) is a second borrow the compiler refuses (error[E0499]). The owner moves nowhere: a pass is a reference and a marker. `PipelineOwner::run_frame` is the only sequencing authority in-tree.

What the type system cannot express is frame COMPLETENESS. A caller may legally drive the passes by hand (`layout_pass().into_paint()`) and skip `run_layout`; the manual phase chain with empty queues is designed behavior (the benches drive the transitions this way; the paint-only frame-2 tests and `tests/paint_before_layout.rs` drive the chain all the way to `run_paint`). So `run_paint` keeps ONE runtime gate: on entry, before any paint work is served, `scheduler.has_layout_work()` returns `Err(RenderError::PaintBeforeLayout)`. The gate reads the scheduler's `needs_layout` QUEUE, not the per-node `NEEDS_LAYOUT` flag: a flag-only mark without an owner-side enqueue is the stale-geometry signal the paint walk's own needs-layout skip handles per node (see the catch-unwind entry above), not a frame-level contract breach. The variant is frame-level by design: a paint `Err` aborts the whole frame, and per-node needs-layout gating is the walk's skip rule, not an error.

No other phase-misuse variant exists. The passes leave no site that could construct one (a layout pass cannot reach paint-phase code; detached subtrees are evicted from the dirty queues at relocation, and a stale id is a walk no-op or `NodeNotFound` downstream), and a variant no path constructs reads as a guard that guards nothing. A future runtime seam (a paint-triggered relayout, a mid-pass detach) adds its own variant; the enum is `#[non_exhaustive]`, so that is not a breaking change.

**Alternatives considered:**

- **Hardening `into_paint` to prove layout ran** (draining or asserting the queue in the transition), rejected: it refuses the legitimate empty-queue chain the benches rely on, and the transition only hands the borrow on by design; completeness is the phase entry's obligation, not the transition's.
- **A per-node `PaintBeforeLayout` carrying the node's `RenderId`** — rejected: the paint walk already skips needs-layout nodes (stale-geometry gate) and the residue scan reports unreached nodes; a paint `Err` aborts the whole frame, so a per-node variant shape would suggest recovery granularity the pipeline does not have.

**Accepted trade-off:** the variant name reads per-node ("paint performed before layout") but its semantics is frame-level, as the variant's Display string ("paint phase began with layout work still pending") and doc state.

### A box says whether it holds its content, and the audit measures

**Rule.** `RenderBox::content_fit` answers one of four things of a laid-out box: its children are
meant to stand inside it (`HoldsChildren`: a flex, a wrap, a grid, a table, an
overflow bar), a text of its own has no room with
nothing to say so (`Text`: a paragraph, and whether the rest is left out, clipped or painted past), its layout is not redone yet (`AwaitsLayout`), or
nothing (`Unjudged`, the default). `PipelineOwner::audit_content_fit` compares the children's
committed rects with the box's size over the nodes the last paint drew
(`PipelineOwner::presented_nodes`, tracks at rest), and leaves out a group at no opacity and a box
of which neither it nor a child has a visible part; a text squeezed to no size is judged only
where it is painted past it in a parent that shows, since
a box of no size is how a screen closes a panel. A child within 0.05 logical px of an edge is
inside.

**Why.** Layout and paint keep nothing for it: no field, no branch in `perform_layout`, no stripe
drawn over the screen. A box that stored how far its children passed it would write that on every
layout of every application for a question only a development client asks. The default is silence
because most boxes let a child stand past them on purpose (a `Stack`, an `OverflowBox`, an `UnconstrainedBox`, a
viewport), and a finding that is wrong once is a finding nobody reads.

**Test.** `a_screen_is_judged_by_the_room_its_content_has` (`crates/flui-testing/tests/screen_audit.rs`).

### A target's size is what scrolling can show of it, and the clip says whether it scrolls

**Rule.** `PipelineOwner::revealed_size` answers how much of a rect a pointer reaches once every
viewport above has shown what it can of it. It follows the clips from the render object up, in the
window's coordinates. A clip that stays put cuts, as the window's edge does. A viewport, which declares
`SemanticsClip::ScrollCache` with the axis it scrolls, cuts across that axis alone; along it the rect is
held to what it is so far, and the viewport's own extent is followed from there. The clip a sliver puts on
its children is the edge of a pinned header or of the viewport, so it goes with the scroll position
along that axis. A popup has a surface of its own, and nothing above it cuts.
A viewport is taken to bring any part of its content into its length, less what the headers pinned
before the target keep covered. Content no scroll position reaches is not taken off, so the audit may
pass a target there.

What is pinned before a node has one source, which a reveal reads too: `PipelineOwner::pinned_before`
asks the parent (`RenderObject::pinned_before_child`), which names the children laid out before it or
the extent of a sticky row, and each such child says in `SliverGeometry::pinned_extent` what it keeps
covered once its end has passed. A sliver of another crate that pins itself or its children answers the
same two questions, and no reader matches on its type.

**Why.** The published rects are cut to what shows now, by every clip alike, so a row of which 4 px show
reads as one 4 px high. Keeping a third rect a node, or marking which clip cut it, would be paid at each
semantics pass for a question only the screen audit asks; walking up from the few elements it judges
costs a frame nothing.

**Test.** `revealed_size.rs` in `tests/`; over real scroll views, `a_target_is_judged_by_the_size_scrolling_gives_it`
(`crates/flui-testing/tests/screen_audit.rs`).

### Text contrast is read from a finished frame's scene, and an unknown background is not a pass

**Rule.** `audit` reads a frame the pipeline already produced and changes nothing.
`PipelineOwner::audit_text_contrast` walks the owner's frame node of a `SceneVersion` in paint
order, as the raster side draws it, in the logical pixels the frame was laid out in: it leaves out
the frame's own first layer, the scale to the device pixels it was painted at, so a ratio the
pipeline took after that frame plays no part. Each paint is kept as the box it may touch and, for
a solid source-over fill under no unresolved layer, the rectangles it surely covers (a rounded
rectangle its two bands clear of the corners; a clip by a path, a superellipse or a difference
surely leaves nothing; a save layer's bounds clip what it holds). A backdrop filter, and a save
layer that composites with another blend mode than source-over, change what is already painted
over their whole region. A text's background is the last solid fill that covers its whole line
boxes inside every clip, with the translucent fills above it composited on, and a translucent
fill painted after it over the whole box is composited over both colours. Anything else touching
the box before it (`UnresolvedBackdrop`), no opaque fill at all (`NothingOpaqueBehind`), the text
under opacity, a filter, a mask, a translucent save layer or a transform other than a scale, flip
or quarter turn, or a fill behind it that such a layer, an unresolved clip shape, a backdrop
filter or a replacing save layer keeps from being known (`UnresolvedEffect`), or anything else
painted over the box after it (`PaintedOver`), bold and regular spans mixed at a size from 18.66
px to under 24 px whose runs do not say which is which (`MixedWeight`), or a run whose painted
font size is not a finite positive number (`NonFinite`), or a run filled with a gradient
(`GradientFill`) makes the text `NotChecked` with why: those
seven reasons are every `ContrastUnknown`. A text under
a clip of any shape is judged against what is behind its box: the clip hides part of the text,
not the fill behind what shows. Colours are the run's own fill or the paragraph command's,
sizes the run's times the axis scale it is painted under; the requirement is WCAG 1.4.3's 4.5:1,
or 3:1 from 24 px or 18.66 px bold, compared as computed: WCAG does not round, and the colours
are exact, so the 0.01 Flutter's `textContrastGuideline` allows for its sampled pixels has nothing
to absorb here. A glyph run whose colour is fully transparent paints nothing and is not judged;
a text with no other run is left out. A text's element is the nearest render object,
the painter or above, with a committed semantics node.

**Why.** The scene holds the colours exactly, where pixels mix the text's antialiasing into the
background. Flutter's guideline samples pixels and passes white text on `#fafafa`
(flutter/flutter#103235). The background is under-approximated where it must cover and
over-approximated where it may touch, so an unknown shape costs a check, never a wrong colour.
Ink bounds are a damage extent and run far past the glyphs, so the laid-out line boxes stand for
the glyphs. The walk keeps its own stack.

**Test.** `text_contrast.rs` in `tests/`.

### Where an element stands is measured on what is drawn, and taken apart by who placed it

**Rule.** `PipelineOwner::standing` (ADR-0582) takes its boxes from the last frame's commands, each
given to the render object that recorded it (`audit::backdrop::drawn_by_each`, the walk of the
contrast audit), and its causes from the laid-out boxes as the window shows them
(`presented_nodes`). A distance between two centres is the sum, over the steps up the tree, of a
child's centre from its parent's, so the terms add up whatever paints or transforms in between and a
render object an application writes needs no code for it.
`PipelineOwner::labels_off_centre`, the rule `off_centre` (ADR-0238 §10), judges by the same reading, and
only against a box the control draws or fills: a laid-out box nobody sees, such as
the room for a finger around a tab, has no middle to be off.
`PipelineOwner::near_misses`, the rule `near_miss`, compares the drawings of neighbours, and tells one only
where neither its drawing nor the box around it lines up with theirs: letters and strokes keep some room in
their boxes, and boxes that line up are what the author placed.

**Test.** `scenario_layout` in `flui-testing`: `the_terms_add_up_however_the_wrappers_nest`,
`an_odd_gap_names_what_keeps_it`; `screen_audit`: `a_label_off_the_middle_of_its_control_is_found`,
`a_neighbour_a_little_off_the_line_is_found`.

### Multi-source design references in this crate

The structural shape of individual components in this crate is designed for Rust and informed by several Rust-side references:

- Dirty and boundary flags in a `RenderFlagsCell` (`Cell<RenderFlags>`) and the offset in an `OffsetCell` (`Cell<Offset>`, two `f64` components; the tree is `!Send + !Sync`); geometry and constraints in the protocol's `LayoutRecord`, mutated via `&mut RenderState`: inline for a box, behind one allocation made on first write for a sliver, so a render-slab slot is sized by the box entry, pinned by `render_node_slot_stays_within_its_budget`), documented in the module documentation of [`src/storage/state.rs`](src/storage/state.rs).
- Reference codebases (GPUI, Iced, Makepad, Vello, Skia) are cited where the structural pattern fits Rust idioms better than the alternative.

---

### Secondary child queries read parent data through an erased per-child accessor

**Rule.** The three query contexts — `BoxDryLayoutContext`, `BoxIntrinsicsContext`,
`BoxDryBaselineContext` — expose `child_parent_data(i) -> Option<&dyn ParentData>` and
`child_parent_data_as::<T>(i)`, backed by a per-node slice the query driver fills from each
child's own parent data. `perform_layout` keeps
its typed `BoxLayoutContext<Arity, PD>::child_parent_data`. A multi-child container of the old form
keeps its sizing math in one ctx-free routine that takes a measuring closure, called
by both `perform_layout` (with `layout_child`) and `compute_dry_layout` (with
`child_dry_layout`), so dry and committed sizes cannot drift apart.

**Alternatives.** Making the query contexts generic over `PD` would change ~120 `compute_*`
override signatures and still downcast inside the driver, which holds `dyn` nodes.

**Trade-off.** Typed parent data on the hot path, erased in the query contexts (touched only by
multi-child containers); the container downcasts to the type it declared itself.

### Dry contexts query child intrinsics through the safe take-out walk

**Rule.** `BoxDryLayoutContext` and `BoxDryBaselineContext` expose the same `child_intrinsic` /
`child_{min,max}_intrinsic_{width,height}` accessors as the layout context. Each context
dispatches one `DryLayoutChildRequest` (`DryLayout`, `Intrinsic`, `Baseline`, and `Content`, the size
in a `Room` that asks), because a context on the
borrowed slot map can hold only one `&mut`-capturing child callback. The dry driver answers
`Intrinsic` with the same take-out `intrinsic_query` it already uses (the queried child is a
different node from the one taken out), sharing the per-node intrinsic cache with the layout
path.
`BoxIntrinsicsContext` answers the other way round as well: `child_dry_layout` and `child_dry_baseline`
measure a child dry inside an intrinsic computation, for a height that depends on how a line breaks
around the child, as a paragraph's with widgets among its words does (ADR-0452 §5;
`an_intrinsic_height_measures_a_child_dry_in_a_query_and_in_a_layout`).

**Why.** Approximating the intrinsic with a loose dry layout gives the wrong answer for exactly
the width-filling children these proxies exist for, breaking dry == committed.

**Alternatives.** One shared request enum for all contexts (dead arms per context); reaching
into the borrowed-arena intrinsic path from the dry driver (imports its aliasing obligations
for nothing).

### Containers record their reported baseline during layout

**Rule.** `compute_distance_to_actual_baseline(&self, baseline)` takes no child channel. A `BoxLayout` says
whose line is its own by the hook `line` and records none. A container of the old form
computes its own baseline while positioning children in `perform_layout`, from the
layout context's `child_distance_to_actual_baseline` and the offsets it just assigned, and
serves it from a field. Nesting composes because an inner container's recorded
value is what the outer one reads. Dry baseline shares the positioning math of the layout.

**Cost.** Such a container pays an eager read of each child's baseline per layout rather than computing
the baseline lazily on first query and memoizing it.

**Alternatives.** A child-query channel on `actual_baseline_raw` would change a widely
implemented signature and need the driver to reconstruct child offsets that containers keep in
their own fields; a lazy memoized query would import `&mut` aliasing into a read that is `&self`
today.

### A follower hit-tests at its last composited position

**Rule.** `PipelineOwner` keeps where each follower of the scene it last applied stands (`FollowerPlaces`,
`src/pipeline/owner/follower_places.rs`): under a transform, or nowhere.
Each boundary's `BoundaryRecord` (and the frame node's record) lists the `Layer::Follower`
effects its content holds with their render ids and the origin they paint at. In
`scene_applied`, the transform of each follower the patch moved (`SceneOwner::moved_followers`), and of each in a
boundary painted since, is read from the applied `SceneVersion` (`follower_transform`), the same
resolution the GPU path uses, and the others keep theirs
(`a_frame_places_the_followers_it_moved_and_no_other`); a version applied to another than the last
one read places every follower (`a_version_the_pipeline_did_not_read_places_every_follower`), and a
debug build resolves those kept as well and compares; a follower that resolves to `None`
(unlinked with `show_when_unlinked == false`, its leader's anchor clipped out under
`LeaderClip::Hide`, or a degenerate chain) is recorded as hidden. The hit-test walk, gated on the
table being non-empty, pushes the transform's inverse on the result's transform stack and maps
the position through it for a follower's subtree, and skips a hidden follower's subtree.
`RenderFollowerLayer`'s hit test stays a plain structural forward; `hit_test_transform`'s
signature is unchanged (`harness_follower_layer_hit_tests_under_a_scaled_leader`,
`harness_follower_layer_hides_with_a_clipped_leader`). The subtree under a follower is recorded
with its accumulated paint origin `o` baked in and the engine applies the resolved transform `M`
outside it, while the walk has already subtracted `o`; the table therefore stores
`T(-o)·M·T(o)`, the mapping paint applies
(`harness_follower_layer_hit_tests_where_its_offset_content_paints`).

**Staleness.** Hit-testing uses the last applied scene, so it is one frame stale. The transform is
computed twice (engine for pixels, rendering for hit-test) because a single computation would
need the downstream engine to write into the upstream owner; both read it off the same applied
version through `SceneVersion::follower_transform`
([ADR-0276](../../docs/adr/ADR-0276-a-follower-takes-its-leaders-full-transform-and-may-hide-with-its-clips.md)).
Input regions place a follower's subtree by the same side table and skip a hidden one
(`harness_input_regions_follow_a_follower_to_its_resolved_position`), and the runtime collects
them after it reports the applied version (`stage_input_regions` after `scene_applied` in
`crates/flui-runtime/src/ui_runtime/frame.rs`).
`PipelineOwner::transform_to` composes the same transform after its step into a follower, so a
rectangle read through it (a menu's anchor, a focus rectangle, a test's tap) stands where the
subtree is drawn and hit (`a_box_under_a_follower_maps_into_the_root_where_it_is_presented`).

### A follower's build hears its leader's geometry after paint

**Rule.** A widget whose build depends on where a leader was drawn (a selection handle sized to
its end's line, an observer that reports where its child landed or how much of it shows)
watches it: `PipelineCell::watch_leader(link, lane) -> LeaderWatch`, a `Listenable` with
`geometry() -> Option<LeaderGeometry>`. The watches live in a registry the cell and the owner
share, so registering never checks the owner out, and an owner replaced through `with_mut` takes
the cell's registry. After a paint's patch is applied, the owner reads the leaders the patch may have moved
(`flui_layer::WatchedLeaders`, below) from the applied `SceneVersion`: `leader(link)`, its layer with the size and the parts, and `leader_placement(link)`, which walks the
leader's chain to the scene root once for a transform and a clip in the surface's device pixels.
The leader's corner under that transform is its origin; `leader_origin(link)` walks the chain again
only where the placement is refused, since a clip with no rect leaves the origin readable. A watch
reports them in logical pixels: the size, the
top-left corner, the map from the leader's local space into the window, and the clip, the window
(the root's laid-out box) cut by every clip the scene paints the leader under, a clip under a
rotation by the rect that covers it. The clip is the paint clip, which cuts pixels: a sibling
painted over the leader does not narrow it, a pinned sliver header over a row included, so it
can be wider than the approximate paint clip `PipelineOwner::presented_placement` reports
(`a_watch_reports_its_leaders_paint_clip_which_a_pinned_header_does_not_narrow`), and clips that
leave nothing, two that only touch the window or each other included, give `Rect::ZERO`
(`a_watch_cuts_its_leaders_clip_by_the_window`). A chain that is not finite, holds a follower
that resolves to nothing, or holds a clip with no rect on the surface (not finite, or partly at
or behind the eye of a perspective) gives no transform and the clip `Rect::ZERO`, never the
window as if the leader were unclipped (`a_clip_behind_the_eye_gives_the_leader_no_place`). Every
logical value is the device value divided by the ratio, the transform's rows included; an edge of
the leader and the same edge of its clip reach the surface along different sums and can still
differ by a unit in the last place, which a reader that compares them allows for. The owner
schedules a delivery into the watch's post-frame lane only when one of these values changed by
more than rounding (`a_leader_watch_reports_a_change_of_its_clip_and_transform`): a reading
apart from the one held by a billionth of its magnitude or of a logical pixel at most, what a
division by another ratio leaves of a stationary leader, is the same reading, and the watch
keeps the value it holds (`a_stationary_leader_is_not_heard_at_a_new_scale_factor`,
`a_watch_hears_a_move_past_rounding_and_not_one_within_it`). The listeners run there, outside
every render-tree borrow.

**Why a watch and not a check after each frame.** A post-frame callback asks for no frame
(ADR-0367), so a widget could re-register one each frame, read its leader and compare; that loop
costs nothing while the presentation is idle, but on every frame an animation runs it costs a
registration and a read per widget, whether or not its leader moved. The values are already in
the applied scene, and the owner that applies it knows when they change. The watch pass compares
the version applied with the one before it, which share all a patch did not write, and reads the
watches whose leader stands under what differs: a spinner in a boundary of its own or beside the
observed rows reads none of them (`leader_watch::a_frame_reads_the_leaders_it_moved_and_no_other`,
over 10 and over 40 rows). The comparison itself visits the effects of each changed content that
holds a watched leader (`flui-layer`'s [decision 9](../flui-layer/ARCHITECTURE.md)). A leader whose
chain does not tell its place is read on every applied scene, and another ratio or window reads
every watch. The pass reuses its buffers across applied scenes and once warm allocates nothing,
whether it reads the watches or not (`transform_allocations::a_warm_leader_watch_check_allocates_nothing`),
except where a watched leader comes to stand at another entry or under another node. It
queues no delivery and requests no frame while the values hold
(`leader_watch::a_watch_hears_only_changes`). The pass itself runs no code the owner does not own: it
stores what each watch reads now and hands back an `AppliedScene`, whose `announce` queues the
deliveries once the owner is back in its cell. The frame-scheduled hook and a `tracing` subscriber
run there, so a watch one of them makes starts from the scene just applied
(`a_watch_made_as_a_change_is_told_starts_from_the_new_scene`), and a panic of one leaves each other
watch its delivery (`a_panic_while_watches_are_told_of_a_change_loses_none`).
A value each render
object reports from `perform_layout` needs an opt-in per object and a flush hook beside it, and
cannot see a move that needs no layout of the object (a scroll, a transform above it).

A leader in a boundary that is kept without repainting is still found in the applied version, so a
boundary that moves without repainting still publishes the leader where it now
stands (`a_boundary_holding_a_leader_is_retained`, `tests/nested_boundary_capture.rs`).

**Lag and coalescing.** A change is known once paint commits, so a follower that rebuilds from it
shows the new value one frame later; that frame paints the same value and queues nothing. The
queued flag clears before the listeners run, so changes painted before the lane runs deliver once
with the newest value (`changes_before_the_lane_runs_deliver_once`), and a change during a
delivery, or after a listener panicked, queues the next
(`a_panicking_listener_keeps_the_next_delivery`).

### A popup boundary ends what its ancestors say of the page

A box whose hooks name a `popup` shows its subtree on the surface of a popup of the window
(ADR-0536 §5, §6). It is always a repaint boundary, painted from its own origin, and each walk that
carries something down the tree starts over at it, except the map between a follower and its leader, which keeps
a scale or a turn above it. Paint opens a `PopupLayer` and resets the cull. The
hit test and the input regions of the window skip it, `PipelineOwner::hit_test_from` starts from it, and
`PipelineOwner::hit_test_with_popups` finds it at the point of the window it is shown at, for a drag.
`presented_nodes` and `presented_placement` keep the corner of the page alone (`popup_placement`), with
the page for a clip. Semantics publishes the page at that corner under no clip, and a node that holds a
popup, at any depth, neither clips its children nor is hidden by a clip, either of which would take the
page from a screen reader (`a_node_past_the_edge_that_holds_a_popup_is_not_hidden`). A sliver cannot be
one: the crate does not compile (`tests/compile_fail/a_sliver_shows_no_popup.rs`).

### Expanded hit areas are resolved after the visual walk

**Kind.** A hit test names the pointer kind asking (`PipelineOwner::hit_test`'s `kind`),
and both walks pass it to `hit_slop_area(size, kind)`: a `RenderHitSlop` sizes its
minimum target for that kind's preset, so a finger and a mouse on one window get their
own areas (ADR-0212 §4). flui-testing's `a_mouse_and_a_touch_get_their_own_preset_and_min_target`
pins it through the runtime's input path.

**Time.** A hit test also names the time it reads motion tracks at: `hit_test` takes
`impl Into<HitQuery>`, and the walk hands `HitQuery::time` to each node's
`hit_test_transform(size, at)` (ADR-0439 §4). A node that draws through a tracked layer answers
the layer's matrix at that time, so a pointer event routed with its own time finds a moving node
where the raster side drew it. A `PointerKind` alone converts to a query at `TrackTime::REST`,
which reads every track at its target.

**Settle.** `PipelineOwner::settle_tracks(at)` hands the raster side's report that a scene came
to rest to the nodes that stated its tracks (ADR-0439 §6). It reads the layers of each
repaint boundary's record that carry a track (`BoundaryContent::tracked_layers`), so it keeps no list of its own, and tells
each node that pushed one settled at `at` through
`RenderObject::track_settled(at)`, then applies the impact the node answers. A node whose track
still moves at `at` is not told, so a report for an older frame, or for a scene the node has
since left, changes nothing. Each hook and each impact runs contained; the first panic is resumed
after every node was told. It runs between frames, never inside layout or paint.

**Rule.** A node reporting `RenderObject::hit_slop_area` never takes a position in the
visual walk. When the walk passes through one whose area holds the position its bounds
missed, it records the node and its distance to that position. `PipelineOwner::hit_test`
then re-walks once per candidate, nearest first and topmost first on a tie, forcing only
that node to take the hit (probing its child at the nearest point of its bounds, then at
its centre), and adopts the first path that passes two checks: the visual path hit no
entry with a pointer target off the candidate's path, and every visual entry off that
path lies in the candidate's composited layer (nearest repaint boundary at or above each
node). A visual hit on a node whose `blocks_hit_slop` holds (an absorbing
`RenderAbsorbPointer`, which is what a modal barrier is) skips resolution entirely.

**Why "off the candidate's path".** A slop must never steal a point that hit another
layer's content, but a point that hit only the candidate's ancestors — the transparent
gap between list items that are each their own layer — hit no other content, so it goes to
the nearest slop. Comparing only the deepest visual entry's layer rejected that gap.

**Why a re-walk, not a wider bounds check.** Testing the area inside the walk would let
the topmost area win even over a target hit visually beneath it. The walk is the only
place a hit is known not to be visual, so the decision waits until the visual result is complete. The cost is one hook
call per visited box when no node has slop; a candidate costs one extra walk.

**Boundaries.** Ancestor bounds still clip the area (the walk never reaches a node an
ancestor rejected), so a gap outside every list item's own bounds stays unreachable.
Anything above that takes the position and blocks stops the re-walk before the candidate.
Semantics geometry ignores the area.

**Known limits.** Distance is measured to the candidate's bounding rect in its own local
space: it is not comparable across differently scaled subtrees, and it ignores a child's
shape (a circle is measured to its box). A `HitSlop` reads its
default `min_target` from the scope's provider on every hit test for the asking pointer kind,
so a live host update applies with no rebuild. Covered by `flui-widgets/tests/hit_slop.rs`
and `harness_hit_slop_extends_the_child_hit_area`.

### Input regions follow what paint draws, mapped once per reporter

**Rule.** `PipelineOwner::input_regions` walks from the root with paint's own gates — a
child its parent did not lay out this pass, a child the parent does not present
(`visits_child_for_semantics`), a node that skips paint, a node still needing layout, a
sliver that is not visible — and asks each node for `describe_input_regions`. It enters only
the nodes that add regions (`RenderObject::reports_input_regions`, answered by the type: its
`adds_regions` hook, or `REPORTS_INPUT_REGIONS` of a `RenderBox` or a `RenderSliver`), their
ancestors and their subtrees: the render tree registers those nodes as they enter and leave
it, and a tree with none returns no regions without walking. A node that reported regions
has its transform and clip composed along its path from the root, through
`RenderTree::child_step` (the same mapping semantics and coordinate queries use)
and each ancestor's `describe_approximate_paint_clip`, starting from the root's box as the
window (ADR-0217 §5).

The gate (a follower resolved hidden, a skipped node, a node needing layout, a sliver that
is not visible) and the step from a parent to a child (its clip, its paint transform, the
follower placement the last composite resolved) live once, in `pipeline::owner::placement`:
the input-region walk, `presented_nodes` and `PipelineOwner::presented_placement`, which
answers one node (a text field's visible part), all compose through them, so a node the
three reach is placed and clipped alike. `presented_nodes` and `presented_placement` also
skip a child its parent left out of the last paint (an offstage subtree):
`a_nodes_placement_agrees_with_what_the_presented_walk_reports` holds the two to the same
answer for every node of its scenes. The input-region walk filters further: it enters a
child only where the parent presents it to semantics (`visits_child_for_semantics`), and
only toward the nodes that report regions.

**Why only toward sources.** The collection runs on every composited frame. A node that
only claims or passes presses contributes nothing outside a move area, and a move area is
a source's region, so a subtree with no source and no source above it adds nothing; walking
it cost the whole tree per frame (95% of a label-change frame over 2 000 buttons). A type
that adds regions without declaring it is a defect a debug assertion names when the walk
passes it; the regions of an undeclared node off every path are never collected.

**Why per reporter, not per node.** Composing a matrix at every node would cost a 4×4
product per node for a feature most trees never use; composing only along a reporter's
path costs `depth` steps per reporter.

**Drops.** A region whose corners (or whose composed transform) are not finite is dropped
with a `flui_rendering::input_regions` warning, never clamped from infinity; so is one
with a corner at or behind the perspective horizon (`w <= 1e-9`), whose corner quotients
can be finite yet describe a mirrored or unbounded shape. An unmappable clip refuses
coverage. Device-pixel projection, `i32` checks and the OS diff are the backend's
(the core host's `input::regions::ProjectedInputRegions`).

**Delivery.** The runtime collects the set when it builds a scene and hands it to
`PlatformWindow::set_input_regions` when the sink accepts that scene, and again on a scale
change or a window move, which need not composite a frame. Pinned by the widgets'
`input_regions` table (`a_transformed_region_reports_its_bounding_box`,
`a_clipped_region_reports_the_intersection`, `a_scale_change_resends_unchanged_logical_regions`,
`a_display_change_at_equal_scale_resends_regions`,
`a_degenerate_transform_drops_the_region_with_a_diagnostic`,
`a_region_crossing_the_perspective_horizon_is_dropped`) and `harness_input_regions`.

**Followers.** A follower's composite-resolved transform (`FollowerPlaces`, the placement
paint and hit-testing apply) is composed at the follower, and a follower resolved to hidden
contributes nothing (`harness_input_regions_follow_a_follower_to_its_resolved_position`).
Slivers report in their paint coordinates at their absolute paint size
(`a_sliver_reports_its_painted_area_as_an_input_region`).

### Suspended layout distinguishes accepted input from retained work

`LayoutPremise` binds a checked admission stamp to the existing relocation owner
seal. A live layout mark advances before dirty-queue dedup; insertion/reassemble
admission and changed root identity do likewise. Generation-validated external
layout replay uses the same mark path, so a continuation must drain that channel
before checking compatibility. Taking, retaining or moving admitted dirty roots
does not advance the stamp. `resume_retained_layout` makes retained debt runnable
without admitting a new authored change or requesting a frame itself.

The stamp becomes permanently untrackable on checked-counter exhaustion and
never matches, including itself; work admission and delivery still continue.
`scheduler::tests` includes `exhausted_layout_premise_keeps_work_deliverable`.
Only the initial terminal counter is seeded privately because a public consumer
cannot reach it in a finite test; actual deduplicated admission, retained-work
transport and delivery run through the scheduler's ordinary paths. This token
has no numeric getter or equality relation and uses no new identity registry.

### Layout and paint contexts lend the UI runtime's text context, one measurement at a time

**Rule.** A `PipelineOwner` holds the UI runtime's `TextContextHandle`
(`Rc<RefCell<flui_painting::TextContext>>`), a constructor argument: `PipelineOwner::try_new` and
`try_new_with_capacity` take it, `new` and `new_with_capacity` exist in a testing build, and there
is no `Default` (ADR-0416 §3, ADR-0565 §3). A pipeline with no
UI runtime behind it (a hot-reload plugin image, a test) passes `TextContextHandle::standalone`, a
context over a collection of its own. The layout walk passes the
cell to every box node it lays out or measures — leaves through `layout_leaf_only`, parents
through `DriverBoxLayoutContext`, box intrinsics asked by a box or a sliver parent — and the
intrinsic, dry-layout and dry-baseline query walks construct complete mutable
contexts for `intrinsic_raw`, `dry_layout_raw` and `dry_baseline_raw`. A render
object receives a fallible `TextContextMut` loan taken from `&mut` context (`BoxLayoutContext::text`,
`BoxIntrinsicsContext::text`, `BoxDryLayoutContext::text`, `BoxDryBaselineContext::text`), so it cannot
lay out a child or query one through the same context while the loan remains in
use. Raw query hooks receive the same complete context; erased layout exposes
`text(&mut self)` rather than an independent source-extraction operation. Drivers
construct layout, intrinsic and dry-query contexts with a `TextSource`, and
`layout_leaf_only` takes one. A separately captured shared handle or driver source
can still alias the resource; acquisition then returns `TextContextBusy`.
Slivers get no text accessor in layout: nothing that measures text is a sliver.

The paint walk mints each painted node's `TextSource` the same way and passes it through
`paint_raw` into its `PaintContext`, whose `text()` lends it only when the render object asks,
so a render object can shape in paint what it draws. `CustomPainter::paint` receives a
`CustomPaintContext` (`src/delegates/custom_paint_context.rs`) that `RenderCustomPaint` builds
from its own `PaintContext`: the canvas, the size, the device pixel ratio and the node's text loan, in the
language `RenderCustomPaint` was given (`PainterLanguage`, ADR-0574 §2). The painter's canvas is
taken from the recorder, in a save of its own, when it is first used, so one that bounds all it draws
(`CustomPaintContext::draw_within`) costs a hidden row no canvas and no shaping. A painter that draws
a chart label lays a `TextPainter` out through it, as Flutter's painter does in
`paint(Canvas, Size)` against the process's font system; FLUI has no such system, so the loan
is the node's. `CustomPaintContext::without_text`, for a painter recorded outside a pass, refuses
with `TextContextUnavailable`. Locked by `custom_paint_text` (`tests/custom_paint_text.rs`).

**Why a channel.** The UI runtime owns its text context (no ambient, engine-wide font
collection), so the context has to reach the render object through the pipeline that lays it
out.

**Alternatives.** Threading `&mut TextContext` down from the UI runtime would change
`PipelineOwner::run_frame`, `run_layout` and every binding and harness that drives them, and
the UI runtime reaches its presentations through `&self`. A lock would put contention on every
measurement. The `RefCell` sits between the UI runtime and its pipelines, borrowed once per
measurement on the owner thread. Overlapping independently held loans refuse the
current operation without poisoning, fabricated geometry, native preparation
debt or automatic retries. Once the competing loan ends, the same query can make
progress. `shared_text_alias_refuses_raw_queries_and_recovers` checks all three
raw query routes through a real paragraph child. Trybuild's
`text_loan_across_query` and `text_loan_across_erased_layout` reject a live loan
across a recursive operation through the same capability. A `RefMut` drops on
unwind, so a panicking layout releases the loan before the
walk's `catch_unwind` turns it into `Poisoned`. Locked by
`a_layout_that_panics_while_holding_the_text_context_releases_it`,
`intrinsic_and_dry_queries_measure_through_the_pipelines_context`
(`tests/text_context.rs`), `tests/frame_unwind.rs` (`paint_span_opens` and its unwind siblings, which check the owner left in the cell keeps the context), and `tests/compile_fail/context_free_pipeline.rs` and `default_pipeline.rs` on `PipelineOwner::new`, and `default_render_tree.rs` on `RenderTree`.

### A change of ratio re-lays out what read the ratio in layout, found by its reads

**Rule.** The layout contexts answer `device_pixel_ratio()`: `SliverLayoutContext`, `BoxLayoutContext`, its erased
form (`ErasedBoxLayoutContext::device_pixel_ratio`, which every implementor answers),
`BoxIntrinsicsContext`, `BoxDryLayoutContext` and `BoxDryBaselineContext` (ADR-0425 §5). The
walk carries the ratio in the node's `TextSource`, minted from a `RatioLender` beside the text
lender, and a read inserts the node into the pipeline's ratio `NodeRecord`.
`PipelineOwner::set_device_pixel_ratio`, when the ratio changes, marks every live node in it for
layout through `commit_needs_layout`, which clears the cached dry layouts and intrinsics of the
node and of the ancestors that consumed them. A node stays recorded while it lives, so a result
cached from a read cannot outlive its invalidation; the record forgets removed nodes once they
outnumber the live tree. A node that stops reading is laid out once more than it needs at the
next change. A context the walk did not build answers `DevicePixelRatio::ONE`. The sliver
layout context answers it by the same record (`ErasedSliverLayoutContext::device_pixel_ratio`,
ADR-0544 §1.11, `a_sliver_that_read_the_ratio_is_laid_out_again_when_it_changes`). A viewport, which lays
out at a whole device pixel of its offset (ADR-0425 §6), is a box and reads its own context.

**Why.** A width a render object resolves in layout (a border folded into an inset) and the band
its paint draws have to be one number, and layout had no way to read the ratio. Recording reads
the way text loans are recorded needs no opt-in from a render object and lays out only the nodes
that read it. Locked by `harness_container_insets_its_child_by_its_resolved_border` and
`harness_a_ratio_change_lays_out_the_nodes_that_read_it` (`crates/flui-objects/tests/`).

### A font collection change re-lays out what measured text, found by its loans, not by an opt-in mixin

**Rule.** Every loan of the text context a walk makes records the node it was made for: the
walk mints each node's `TextSource` from a crate-private `TextLender` (the context's cell and
the pipeline's text `NodeRecord`, a set of `RenderId`s), and `lend` inserts the node before it
borrows. `PipelineOwner::apply_font_change` reads the collection's generation through a
`try_borrow` of the context: while the context is lent (a drain run from inside a
measurement) it does nothing and the change waits for the next drain, rather than panic. When
the generation differs from the one the pipeline last applied, it admits that
generation and takes the complete measured set before diagnostics. Each live
node receives independent layout and paint marks through the canonical dirty
commits; the layout walk clears cached intrinsics and unpoisons affected nodes.
Visual-update delivery follows each admitted mark outside notifier storage
guards and borrows the same recovery scope. `drain_pending_dirty` applies the
font change last. `run_frame`
drains before its first phase; runtime owner activity applies queued admissions
outside caller-held storage guards. Host-facing pending-work reads inspect
accepted metadata and do not drain callbacks or diagnostics. A test's
`TextContextHandle::source` records nothing.

The accepted generation owns the complete measured-node invalidation tail.
Diagnostics and visual-update callbacks cannot erase later nodes or independent
layout/paint marks after an earlier failure. Recovery preserves the first cause
and a subsequent ordinary frame consumes the already accepted work without a
new font registration. `tests/text_context.rs`
(`font_change_diagnostic_failure_preserves_every_measured_paragraph`,
`font_change_wake_failure_preserves_every_measured_paragraph`,
`competing_font_change_failures_preserve_the_diagnostic_and_measured_tail`) includes diagnostic-only,
wake-only and competing failures and observes both actual paragraphs after
recovery.

**Why.** A face registered after text was laid out can change what that text measures to, and
the node that measured it cannot notice: the painter's cache heals only when asked to lay out
again. The pipeline already hands out every loan, so it knows exactly which nodes depend on the
collection, including a third-party render object that measures through `ctx.text()` with no
code of its own.

**Divergence from Flutter.** Checked at flutter `1be6586f8`: `RelayoutWhenSystemFontsChangeMixin`
(`rendering/object.dart:4718-4784`) is opted into per render-object class, subscribes each
attached object to the process-wide `PaintingBinding.systemFonts` notifier
(`painting/binding.dart:173-205`, fed by the engine's `'fontsChange'` system message), and on a
notification schedules a frame callback that calls `markNeedsLayout` in the next frame's
transient-callback phase. That `loadFontFromList` sends `'fontsChange'` is recalled, not
checked. FLUI differs on purpose:

- nothing opts in: measuring through the context is what registers a node, so no text render
  object can forget the mixin;
- no global notifier: each pipeline compares its collection's generation at its next drain,
  before build and layout, the same boundary Flutter's transient callbacks run at;
- paint is marked explicitly, since a repaint boundary's retained layer would otherwise keep
  the old glyphs of a node whose size did not change;
- the cost moves to the frame path: one hash-set insert per measurement, where Flutter pays one
  listener per attached text object.

**Accepted trade-off.** The record is sticky: a node that measured once stays recorded until the
next change takes the set, so a node that stopped measuring text is laid out once more than it
needs, at worst. A removed node's id is skipped (render ids are generational, so a reused slot
never matches it), and each drain drops the removed ids once the set holds more than twice the
live tree: an app that never registers a font keeps a set bounded by its live nodes, not by every
text node it ever built. Locked by `tests/text_context.rs`, where
`the_record_stays_bounded_without_a_font_change` rebuilds a paragraph 500 times.

### Withdrawn native sizing restores layout eligibility without publishing geometry

When a presentation withdraws its suspended sizing attempt, the runtime uses
`PipelineOwner::resume_retained_layout` to release the blocked layout queue.
This changes scheduling eligibility only: it admits no new sizing input, runs no
callback, requests no wake and accepts no geometry. Receipt authority,
uncommitted replacement readiness and presentation completion remain with the
runtime's sampling operation
([ADR-0199](../../docs/adr/ADR-0199-presentation-sampling-recovery.md)).

`flui-runtime`'s `tests/contracts/text_frame.rs`
(`unknown_deadline_withdraws_the_old_receipt_and_recovers_fresh_geometry`,
`an_animated_size_resumes_its_original_tick_after_host_service_yields`, and their siblings) exercises
the real runtime owner, obsolete receipt refusal, fresh geometry and delayed
completion. Its unknown-deadline and diagnostic-invalidation rows distinguish
withdrawal from successful completion. Authored invalid-text parking retains
[ADR-0181](../../docs/adr/ADR-0181-fallible-text-and-layout-measurement.md)'s
changed-input contract.


### Hundredth quantization preserves large finite constraints

`BoxConstraints::round_for_cache` multiplies by 100 only when the product remains
finite. Larger finite values already have representable spacing far above a
hundredth and remain unchanged. The objects consumer `tests/render_object_harness.rs` checks a
large finite requested width under a different finite parent maximum, and
ordinary hundredth rounding; this pins actual geometry rather than a getter.

### Layout reporting discards failure payloads after reading them

A custom layout may panic with an opaque payload whose destructors also
panic. The leaf, nonleaf Box, and nonleaf Sliver boundaries keep that payload
while they borrow its text and invoke tracing subscribers. A reporting panic
is secondary: its payload is discarded without another diagnostic, preserving
the original layout `Poisoned` error. Once the reporting borrow ends, the
source payload goes to `flui_foundation::panic::discard_payload`, which runs
its destructor under containment
([ADR-0281](../../docs/adr/ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)
§2). Outgoing user-owned render objects and callback envelopes are withdrawn
before callouts and destroyed under the operation's containment after a
failure (ADR-0281 §3). These are scoped retirement rules, not a process-global
failure boundary. The Miri-running
`owner::tests` exercises both text forms through the leaf,
recursive Box and recursive Sliver boundaries without disabling leak checking.
Recursive rows register actual children and then lay out a healthy replacement
after the failed subtree retires.

`layout_failures_are_reported_and_recovered_from` exercises an ordinary
payload and a panicking subscriber on the leaf, Box and Sliver boundaries.
Each row then lays out a healthy replacement. Nonleaf rows attach actual
children and use the public recursive layout driver. Sliver failures reach their
Box host through the declared zero stand-in and degraded-geometry contract;
replacement slivers provide their actual geometry.

### Finite grid windows saturate index arithmetic before item bounds

A finite scroll or cache extent may exceed the range of `usize` rows. Grid
layout saturates row-to-item multiplication before the render object clips to
its finite item count. A huge cache therefore covers existing items, while a
huge leading offset lies beyond them; neither wraps into an unrelated row.
In `tests/sliver_grid.rs`, `huge_finite_cache_lays_out_all_existing_items`,
`huge_finite_scroll_has_no_visible_items` and `primary_geometry` run both public layout cases and an ordinary band
control, checking published extents and the cached items' committed geometry.

### Layout enters a node through `layout_dirty_root` or `layout_leaf_only`

**Rule:** the pipeline lays a node out through one of two entries, chosen by whether the object can have children.

**Choice:** [`PipelineOwner::layout_dirty_root`](src/pipeline/owner/layout.rs) is the pipeline's dispatcher for a node that can have children: it enters each node through `SubtreeArena` ([`layout_subtree_borrowed`](src/pipeline/owner/subtree_arena.rs)), hands `perform_layout_raw` the walk's answers as `ErasedBoxLayoutContext`: the children, their parent data and the child-layout callback. `RenderEntry::layout_leaf_only` ([`src/storage/entry.rs`](src/storage/entry.rs)) lays out a leaf from its constraints, the text context and `has_parent`; the pipeline uses it for pure-leaf objects and the test harness drives it directly. `RenderEntry` has no `clear_needs_*` forwarders: a caller clears a dirty flag through `entry.state().clear_needs_*()`, so `RenderState` is the one surface that writes the flags.

### `PipelineOwner::counters` are monotonic totals; a frame driver differences them

`PipelineOwner::counters()` returns work totals since the owner was constructed. They are monotonic because a frame is not one call on the owner: the layout↔build fixpoint runs `run_layout` several times before the frame's `run_frame`, and the owner has no frame-begin hook. A frame driver reads the counters before and after its frame and takes `after.since(before)`. `flui-testing`'s `HeadlessHost::pump_reported` is that driver headlessly, over a frame of the UI runtime, for the scenario tester's `Frame::report`.

| Counter | Counted where | What it counts |
|---|---|---|
| `layout_passes` | `run_layout`, after `take_layout_batch_shallow_first` | non-empty layout batches; a pass with no dirty entry adds nothing |
| `layout_roots` | the scheduler's `layout_drained_total` | dirty layout entries drained, including ones skipped as already clean |
| `layout_mark_steps` | `DirtyTracker::commit_needs_layout`, per node it marks | nodes the layout-invalidation walks marked; a walk stops where an earlier one settled the path, so N sibling marks cost N + depth (`sibling_layout_marks_share_one_ancestor_walk`, `tests/layout_dirty_root.rs`) |
| `nodes_laid_out` | `SubtreeArena`'s box and sliver record sites, drained in `layout_dirty_root` | nodes past the clean-child short-circuit; a cache hit and an intrinsic query do not count |
| `nodes_acquired` | `SubtreeArena`'s walk entry sites | render nodes the layout walks entered, including nodes served from a cache |
| `nodes_painted` | `FragmentComposer`, after a paint recorded the node | nodes a paint walked, one it took out again because a clip hides it included; a boundary kept as it is is not a paint, and a node only measured is in `nodes_measured` |
| `nodes_measured` | `FragmentComposer`, after a measure recorded the node | nodes a measure walked to learn how far a subtree whose box a clip hides reaches (ADR-0490 §4); one painted after it is in `nodes_painted` too |
| `canvases_measured` | `FragmentRecorder::canvas`, taken by `FragmentComposer::finish` | runs a measure lent a canvas for: a node that bounds all it draws (`PaintContext::draw_within`) is lent none (`a_type_that_bounds_all_it_draws_is_lent_no_canvas_out_of_view`, `flui-objects`) |
| `layers_produced` | `FragmentComposer::seal_picture`, `push_layer`, and `refresh_boundary`'s patched effects | scene entries created fresh this pass, including effects a composited-layer update patches into a republished content |
| `layers_reused` | `FragmentComposer::seal_picture` and `refresh_boundary`'s unpatched entries | chunks a repaint kept, for the render objects that owed no paint and for those whose paint recorded the same commands again, and entries a composited-layer update shares unchanged with the content it replaces |
| `scene_ops` | `SceneWriter` buffered patch operations | publishes, placements and retirements buffered by paint (ADR-0304 §3) |
| `semantics_nodes_updated` | `run_semantics`, from `SemanticsOwner::flush`'s return | nodes in the delivered accessibility update; 0 when the diff is empty |
| `frames_produced` | `run_frame` | frames whose paint pass committed its scene work |

The composer's counts are folded into the owner only on `run_paint`'s commit path, so a paint pass that fails partway adds nothing. Every field is a plain integer (a `Cell` on the `!Send` layout arena): no atomics, no locks. `perf_counters_are_live_on_a_full_reassemble` (`crates/flui-widgets/tests/perf.rs`) pins that every counter `FrameReport` lists but `nodes_measured` and the damage, depth, mount, creation, hit-test and shaping ones moves on a full frame, `layers_reused` included, since the repaint records the same commands (not that each of a counter's
increment sites does), and `perf_scrolling_a_10k_list_one_screen_lays_out_only_the_band` bounds `nodes_laid_out` by the band; the exact per-counter rules above are unasserted.

`PipelineOwner::probes()` ([`src/testing/probes.rs`](src/testing/probes.rs)) adds the totals only a test reads, compiled only with the `testing` feature, so a build without it carries neither the fields nor their bumps: `render_objects_created`, bumped in `attach_inserted_node`, which every insertion path calls once per node it inserts, and `hit_test_nodes_visited`, bumped where the box and the sliver hit-test walks enter a node, so a delivery's walk, a resting pointer's hover check after a frame and a hit-slop retry each count the nodes they enter (`a_hit_test_counts_the_nodes_it_enters`); and `hit_test_child_rects_read`, bumped where `ChildRects` reads a child's rect for a parent's search (ADR-0440), which a node count cannot see because a search enters only the child under the position however many rects it reads (`harness_flex_hit_search_matches_the_linear_scan`). `children_looked_at`, bumped where a paint comes to one child by itself, tells a repaint that steps over hidden children by blocks from one that asks each (`a_repaint_of_a_long_column_looks_at_the_rows_of_the_blocks_in_view`). `PipelineCounters` does not carry them.

## Thread safety

`flui-rendering` runs in the render pipeline, on one thread per presentation. Per-node state changed through `&self` is a `Cell` (ADR-0323 §1); the only value that leaves the owner thread is `RenderInvalidationHandle`. No lock sits inside `perform_layout` or `paint`.

| Site | Primitive | Category | Notes |
|---|---|---|---|
| `RenderEntry<P>::render_object` (`src/storage/entry.rs`) | plain `Box<dyn RenderObject<P>>` | Owned by value | Mutable access via `&mut self` from `&mut RenderTree`. |
| `RenderState<P>::flags` (`src/storage/state.rs`) | `RenderFlagsCell` (`Cell<RenderFlags>`) | `Cell` (single-threaded tree) | Dirty flags and boundary bits, `WAS_REPAINT_BOUNDARY` among them. |
| `RenderState<P>` layout generations and `placed_by` (`src/storage/state/offset.rs`) | `Cell<u32>` (a node's own generation stands in its layout record), `Cell<Option<RenderId>>` | `Cell` (single-threaded tree) | Whether the parent placed the node in its current pass. |
| `RenderState<P>::layout` (`src/storage/state/layout_record.rs`) | `P::LayoutRecord`: `BoxLayoutRecord` (inline `Size` and `BoxConstraints` with two presence bits) or `SliverLayoutRecord` (`Option<Box<_>>`, allocated on first write), each beside the layout generation, a `Cell<u32>` | Mutable via `&mut self`, the generation via `&self` | Set and cleared via `&mut RenderState` during layout; no lock required. |
| `RenderState<P>::offset` (`src/storage/state/offset.rs`) | `OffsetCell` | `Cell` (single-threaded tree) | Paint position. |
| `PipelineCell` / `WeakPipelineCell` (`src/pipeline/owner/cell.rs`) | `Rc` slot holding the presentation's `PipelineOwner`; `WeakPipelineCell` is its `rc::Weak`, which stops upgrading once the presentation closes | Owner-thread shared infrastructure | One presentation's pipeline, owned by that presentation on its one thread (ADR-0043); clones share the owner. `PipelineCell` and `PipelineOwner` are `!Send + !Sync`, pinned by `assert_not_impl_any!` in `cell.rs`. A render object never stores a cell (it would close an `Rc` cycle) and the tree holds no back-reference to its owner. No lock guards the pipeline. |
| `RenderInvalidationHandle` (`src/pipeline/handle.rs`) | `DirtySender` plus `RenderId` and `AttachmentEpoch` | Cross-thread dirty marks | The one part of the pipeline that leaves the owner thread: it marks one render object dirty for the attachment interval it was minted in. `Send + Sync`, pinned by `assert_impl_all!` in `handle.rs`. |
| `RenderTree::nodes` (`src/storage/tree.rs`) | `NodeSlab` | `!Sync`: its nodes hold `Cell`s | No `unsafe impl`. |
| Viewport listener list (`OffsetListeners`, `src/view/viewport_offset.rs`, held by `ScrollPosition`) | `Notifier` on the owner thread | Listener registry | Off layout/paint hot path. A fixed offset never notifies, so `FixedViewportOffset` has no list. |
| `PipelineOwner::frame_arena` (`src/pipeline/owner.rs`) | `flui_foundation::arena::FrameArena` (`Cell` bump cursor) | Owner-thread scratch | ADR-0328. The semantics pass resets it as it begins and takes its fragment lists, conflict marks and reading-order scratch from it, and the nodes it builds (their child lists, the nodes that take the place of the last ones, the staged records) from `PipelineOwner::built_arena`, a second `FrameArena` reset with it, so a built list never sits above scratch the walk frees after it; each list borrows the arena, so none outlives the reset. `!Send`, like the owner. |
| `PipelineOwner::text` (`src/pipeline/text_context.rs`) | `Rc<RefCell<TextContext>>` | Owner-thread shared infrastructure | The UI runtime's text context, shared by its presentations' pipelines. Borrowed once per measurement, never across a child's layout; `!Send`, like the owner. See "Layout and paint contexts lend the UI runtime's text context". |

The layout walk reaches a node only through an `EnteredNode` (`src/storage/node_slab.rs`), which holds the slot's in-flight bit while it lives and wraps the one pointer into the slot; `src/pipeline/owner/subtree_arena.rs` has no `unsafe`. The entry and the walk types holding it are `!Send + !Sync` by the language default, with no manual impl, pinned by `static_assertions::assert_not_impl_any!` on `EnteredNode`, `SubtreeArena` and `LayoutFrame`; confinement to the constructing thread is structural, with no runtime thread check.

---

## Notes

- **No lint covers a lock on per-node render storage.** Clippy cannot express "field of type `RwLock<X>` where `X` is a trait object locked in method `foo`", so the storage shape and review hold the rule.

### Hit traversal refuses transforms without a computed finite inverse

At both node-hook and context-child boundaries the pipeline maps failed
`Matrix4::try_inverse` admission to a miss (ADR-0113). It never
uses the forward matrix as a substitute for the inverse. Refusal occurs before
the descendant callback, so the rejected subtree contributes no entries and
cannot block a healthy sibling. Successful scopes keep their existing unwind
restoration.

At the node hook the walk inverts `hit_test_transform` once: the inverse goes
onto the result (`HitTestResult::with_inverse_transform`) and maps the
position, so the node's `hit_test` receives its position in the transformed
space. A configuration shown through a matrix (the
hook `transform`: `RenderTransform`, `RenderAnimatedTransform`, `RenderContainer`) hit-tests that position directly and inverts nothing;
an animated transform reads its value once per visit, in `hit_test_transform`.

The default `RenderBox::hit_test` follows the arity: a leaf is hit inside its
own size, and anything that can have children is hit only through one, tested
topmost first at its layout offset — a parent that keeps the default neither
swallows its children's hits nor claims its empty space
(`default_parent_hit_test_reaches_its_children`).

`tests/hit_test_pipeline.rs` includes
`nested_tiny_transforms_emit_the_correct_local_hit_point` (real nested
`RenderTransform` objects), and the `singular_*_transform_refuses_before_hit_and_preserves_sibling`
and `nonfinite_*_transform_refuses_before_hit_and_preserves_sibling` rows for
node and context boundaries. The latter use consumer-defined render objects
that would claim a hit if invoked, then check a healthy sibling's emitted local
point and repeat the walk. Existing `caught_*_scope_restores_hit_coordinates`
rows retain the unwind contract.
