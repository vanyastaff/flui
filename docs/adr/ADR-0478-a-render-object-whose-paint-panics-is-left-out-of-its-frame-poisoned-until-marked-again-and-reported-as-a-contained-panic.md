# ADR-0478: A render object whose paint panics is left out of its frame, poisoned until it is marked again, and reported as a contained panic

- **Status:** Accepted (2026-12-17)
- **Date:** 2026-12-17
- **Related:**
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (panic containment),
  [ADR-0048](ADR-0048-frame-transaction-boundary.md) (the frame transaction and its reports),
  [ADR-0446](ADR-0446-a-window-is-opened-through-a-context-capability-and-closes-with-its-owner.md)
  (a root that panics while mounting fails its window's open),
  [ADR-0062](ADR-0062-the-paint-queue-is-the-cross-pass-record.md) and
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §10
  (what a failed paint pass keeps),
  [ADR-0258](ADR-0258-owner-turn-panic-boundary-and-terminal-exit.md) §6 (the backoff of a
  dropped frame),
  [ADR-0463](ADR-0463-a-layer-that-fails-to-record-is-left-out-of-its-frame-and-the-walk-restores-the-state-it-entered-with.md)
  and [ADR-0540](ADR-0540-a-display-list-whose-recording-panics-is-left-out-and-its-frame-is-drawn-again-at-once.md)
  (the engine side: a list the engine panics on is left out of its frame too),
  [ADR-0305](ADR-0305-one-gpu-context-serves-every-surface-through-a-raster-executor.md)
  (the raster side's contained panic)
- **Revised:** 2026-12-23: §1 states where a panicked recording drops and what a panic in a measure
  is (ADR-0490 §4). 2026-12-17: rewritten after its design read. The hole draws the fill a failed
  build shows, hit testing and semantics follow what it drew, poison has a table of its own that
  only the node's own invalidation lifts, and the report is a kind of its own, sent once per
  failure streak, bounded, and raised by the test hosts.
- **Sources:** `flutter/flutter@493b58a7f9` (tag 3.50.3)

## Context and problem statement

At `dee25441e2`; paths are under `crates/flui-rendering/src/pipeline/owner/` unless named:

| Fact | Evidence |
|---|---|
| One `catch_unwind` per node wraps `paint_raw`, `paint_effects` and `own_effect_layers` | `paint.rs:1001-1011` |
| Its arm clears the node's effects, calls `FragmentRecorder::abandon` (scopes, canvas, ops back to the node's start), discards the payload and returns `Poisoned { phase: Paint }` | `paint.rs:1014-1024`; `crates/flui-rendering/src/context/paint.rs:393` |
| Before the catch the walk takes the node's flags: `laid_out`, `paint_changed` (set on the marked node alone), `needs_paint`; a pending composited-layer update is recorded as consumed | `paint.rs:870-899`; `crates/flui-rendering/src/pipeline/scheduler.rs:409-415` |
| `paint_raw` records the node's ink and `FragmentOp::Children`/`ChildAt` markers; the walk paints the children at those markers after it returns, so `abandon` drops the children with the ink | `paint.rs:1062-1283` |
| A paint mark walks up to the boundary and stops at the first node already flagged | `scheduler.rs:412-445`, the rule at `:426` |
| `layer_patches_for` catches a target's `paint_effects` and returns `Poisoned { phase: LayerUpdate }`; its `Ok(None)` means "repaint instead", which `refresh_boundary` serves by repainting the boundary | `paint.rs:696-697,757-767,1507-1541` |
| The walk takes `&self`; a pass that returns `Err` commits nothing and keeps the queue; a panic outside every node's catch unwinds out of `flush_paint` | `paint.rs:791`; `paint.rs:307-315`; `paint.rs:143-150` |
| The runtime reports the error, calls the embedder's handler and retries with backoff up to 1 s; the window keeps its last frame | `crates/flui-runtime/src/ui_runtime/frame.rs:267-269`; `crates/flui-runtime/src/frame_failure.rs:238` |
| It drains a view's recovered panics once after the whole attempt, outside its catch, a Tail or Scene unwind included | `ui_runtime/frame.rs:215-224` |
| `FrameFailureKind::RecoveredPanic` names a view's lifecycle hook (`view_type_id`, `hook`, `at`); both first-mount witnesses fail a window's open on it | `frame_failure.rs:396-420`; `crates/flui-app/src/app/runner/window_host.rs:369-381`; `crates/flui-testing/src/host/windows.rs:122-136` |
| The headless host raises a dropped-frame report after the pump and lets a contained one pass | `crates/flui-testing/src/host.rs:25-35,995-999` |
| Layout poison is its own table: a panic is `Structural` and poisons at once; a re-poison after a lift logs at debug until a success | `poison.rs:55-62,100-107` |
| Hit testing, input regions and the presented walk read `last_child_paint_orders`; an absent entry means every child was drawn | `placement.rs:110-118`; `hit_test.rs:136-165`; `input_regions.rs:170`; `presented.rs:150`; `paint/child_order.rs:69-81` |
| Semantics skips a child by its placement stamp and `visits_child_for_semantics`, not by paint | `semantics.rs:850-870`; `semantics/graft.rs:236-245` |
| A build panic is replaced by `RenderErrorBox`: dark red in debug, grey in release | `crates/flui-objects/src/proxy/error_box.rs:1-38` |

Flutter 3.50.3 clears an object's paint flags, then runs `paint` in a `try` whose `catch` reports
the error (`packages/flutter/lib/src/rendering/object.dart:3582-3591`): a throw loses the object's
paint and its children's, which `paint` paints, and the object paints again when it is marked.
`FlutterError.dumpErrorToConsole` prints the first error in full and each later one as a line
(`packages/flutter/lib/src/foundation/assertions.dart:1024-1043`). `flutter_test` keeps a
reported error and fails the test at its end unless the test took it with `takeException`
(`packages/flutter_test/lib/src/binding.dart:1641-1646,1725-1731`).

So one render object whose paint panics on every call stops its window: the retries run at the
backoff cap and nothing else on screen moves. What does the frame show in place of such a node,
when is it painted again, and how does the panic reach the application and its tests?

## Decision drivers

- **One broken object does not stop a window.** The rest of the window draws, animates and takes
  input.
- **A frame draws nothing a failed paint would have had to decide.** A node's paint decides its
  children's clips, transforms and order and which of them show at all (an `IndexedStack`, an
  `Offstage`, a viewport); after a panic none of that is known. This is what remains of the rule
  this record replaces, "no partially painted frame is presented".
- **The failure is visible where it happened**, as a build panic is.
- **What the frame does not draw, input does not reach:** hit testing, input regions and the
  accessibility tree agree with the frame.
- **No spin:** a node is painted again only when its own state changes, and one failure streak
  makes one report.
- **Nothing is lost:** the first panic of a streak reaches every report a recovered panic
  reaches, whatever happens to the frame after paint, and the reports are bounded.
- **A test fails on a paint panic** unless it takes it.
- **A frame without a panic costs what it costs today:** no allocation, no extra pass.
- **The engine side is not this record's:** a panic there is the engine's defect (ADR-0540).

## Considered options

1. Discard the frame, as today.
2. Leave the node's subtree out of the frame.
3. Keep the nearest repaint boundary's last committed content.
4. Fill the node's box with the error fill a failed build shows.
5. Drop only the node's own ink and paint its children where its last paint put them.
6. Serve the node's last committed fragment.

## Decision

Chosen option: 2 with 4. The node's box is filled and its subtree left out, because this is the
only option that draws nothing the failed paint would have decided, shows where the failure is,
and costs nothing on a frame without a panic.

- **Option 1** keeps the last frame, but the tree goes on taking input while frames drop, so a
  press lands on what the screen no longer shows, and the retry spins at the backoff cap for as
  long as the node panics.
- **Option 3** freezes healthy content beside the node, the whole window when the boundary is the
  root, with the same stale input; its rewind would restore the composer's slots, serve marks
  and update tails on an unwind several levels deep.
- **Option 5** draws children without what the node's paint gives them: a viewport's children
  spill over the window, an `IndexedStack` shows every page, an `Offstage` child appears.
  `last_child_paint_orders` keeps the slots, not the clips and transforms the node's
  `FragmentOp::Push` and `PushTransform` open.
- **Option 6** keeps every node's fragment (its ops, scopes and child markers) across frames: an
  allocation and a copy per node per frame on the healthy path. A node that panics on its first
  paint has none, and what it shows contradicts the node's current state.
- **Option 2 alone** leaves an invisible hole in a release build while a build panic shows a
  box, and a panicking ancestor of the whole window blanks it with no sign of where. With option
  4 that window shows the fill, which is the frame it has: its content's paint failed.

### §1. The catch and what the frame draws

- **Form.** One `flui_foundation::panic::catch` per node wraps `paint_raw`, `paint_effects` and
  `own_effect_layers`, and one `skip_paint`, which can ask a transform for its matrix; its
  `CaughtPanic` keeps the text, and the
  `#[expect(clippy::disallowed_methods)]` at the two catch sites goes.
- **Recorder.** On a panic the walk takes the node's effects, which are plain values of the
  framework, and calls `FragmentRecorder::abandon`, which hands back what the node recorded. What of
  it can run a caller's code when it drops goes to the scene's owner (`SceneWriter::discard`,
  ADR-0490 §4) before the panic is recorded, since recording it runs a subscriber's code. It drops
  with what the frame releases, once the pass has committed, so a destructor that panics there fails
  that release and the paint's panic stays the one reported for the node.
- **A measure.** The paint that learns how far a hidden subtree draws (ADR-0490 §4) is caught here
  as well, and a panic in it is a paint panic of the node: reported once, and the node is poisoned.
  Only a painter that had read its commands back (ADR-0490 §4) is not told of, since a measuring canvas
  keeps no command of a text: the paint that follows in the same pass calls it again and decides.
  A measure does not enter a node that is poisoned, and leaves its marks: the paint that follows
  finds the retry they ask for (§3).
- **The fill.** The walk records one run for the node: its box filled with
  `flui_rendering::error::error_fill()`, at the node's origin and without its effects. The box is
  a box node's committed size, or a sliver's paint extent across its cross-axis extent on the
  side its axis direction paints. `error_fill` returns the debug or the release colour
  (`DEBUG_ERROR_FILL`, `RELEASE_ERROR_FILL` in `flui-rendering`'s `error` module), which
  `RenderErrorBox` reads as its background too. No text is drawn; the text is in the report
  (§5).
- **Children.** None is painted. The walk ends as for a node that painted no child: the node's
  entry in `last_child_paint_orders` becomes the empty order, and the pass commits it with the
  bump of `hit_records_revision` every commit makes.
- **Return.** The node's reach is the fill's; every ancestor finishes as on a normal return.
- **The walk returns no error.** With both poison returns gone nothing in the walk fails:
  `paint_owed`, `serve_alone`, `paint_subtree`, `place_boundary`, `refresh_boundary` and
  `layer_patch` return their values without `RenderResult`, and `run_paint`'s `Err` arm
  goes. A panic outside every node's catch (a `tracing` subscriber, a visual-update callback)
  still unwinds out of `flush_paint`, and the runtime reports a `SegmentPanic` in
  `SegmentPhase::Pipeline`. The pass commits nothing then and the queue stays, the rule ADR-0062
  and ADR-0304 §10 keep for that case.

### §2. Layer updates

- **The catch.** `layer_patch` catches a target's `paint_effects` the same way, records the
  target in the pass's caught set (§3) and returns `None`, "repaint instead", as it does for a
  shape mismatch.
- **The repaint.** `refresh_boundary` repaints the boundary. The walk reaches the caught target,
  finds it in the caught set and draws its fill without calling its paint again. Every other
  target is painted with its current effects and its request is consumed as any repaint consumes
  it, so its flag clears at the commit.
- **One outcome.** A layer-update panic and a paint panic leave the same frame. Keeping the
  boundary's committed content was weighed and rejected: it shows the node with the effects that
  panicked, strands the requests of the other targets (their flags stay set and refuse their
  next marks, `scheduler.rs:590`), and the node turns into a hole at the next unrelated repaint
  with no event of its own.

### §3. Poison

- **Owner.** A table of its own, `PaintPoison` in `pipeline/owner/paint_poison.rs`: an
  `FxHashSet<RenderId>` behind `contains`, `commit`, `evict` and `clear`. The paint walk is its
  one writer. `LayoutPoison` and its readers are unchanged and never read it, and
  `is_layout_poisoned` keeps its meaning; a node poisoned in both phases has an entry in each,
  and each phase lifts only its own.
- **Inside a pass.** The walk holds `&self`, so the pass keeps its own record of what each
  node's paint came to, in the composer's work: caught, with its report, or, for a node
  poisoned when the pass began, painted without a panic. That record owns the node's status
  for the rest of the pass, since the first reach spent the node's flags: a later reach (the
  layer-update repaint, a boundary a take-back unserved and a later placement served again,
  a child its parent paints twice) fills a caught node without calling its paint, and paints a
  node that recovered, though the table holds it until the commit.
- **Commit.** Where the pass commits its child orders and consumed updates, in one step that
  runs no code the owner does not own, the caught nodes enter `PaintPoison`, their reports
  enter the owner's queue (§5), the poisoned nodes that painted without a panic leave the
  table, and each node that entered or left is queued for semantics (§4). The wake those marks
  owe goes out after the pass has run the rest of its code. A pass that unwinds before the
  commit commits nothing: its retry catches a node it caught again, and paints every poisoned
  node it reaches, whose own invalidation the unwound pass may have spent; one that unwinds
  after it leaves the table, the queue and the semantics marks in step.
- **Skip and retry.** The walk takes and clears the node's flags first, as for every node, and
  records a pending composited-layer update as consumed. Then a node in `PaintPoison` is painted
  again only when it carries an invalidation of its own: `laid_out`, `paint_changed` or
  `needs_composited_layer_update`. Otherwise it draws its fill without calling its paint.
  `needs_paint` alone does not retry: a descendant's mark sets it on every node up to the
  boundary, and a sibling's repaint walks every inline node of its boundary.
- **Marks keep reaching the node.** Since the flags clear before the decision, the node's own
  next mark finds it clean and reaches the scheduler. A descendant's mark need not reach it, since
  it retries nothing. A descendant left flagged inside the hole stays flagged until the node
  paints it again, so its later marks stop at its own flag and request no frame, which would draw
  nothing new.
- **What lifts it**, each read from the node's flags by the walk: a paint mark of the node from
  any producer (`commit_needs_paint` sets `PAINT_CHANGED` on the node it marks), a layout of it
  (new constraints, an input change, a relocation), a composited-layer update of it, and
  `PipelineOwner::reassemble`, which clears the table, since a hot reload may have replaced the
  code. A node that leaves the tree is evicted beside its `LayoutPoison` entry.
- **No retry class.** A paint panic is deterministic for the node's state: `paint_raw` sees its
  recorder and its text source alone (`paint.rs:936`), and a state it reads that changes marks
  it. A timed retry or a budget runs the same panic again. The layout table's retriable class is
  for errors the pipeline returns (`NodeNotFound`, `TextContextBusy`), and it poisons a layout
  panic at once too.
- **Cost.** A frame reads the table and the caught set only when they are not empty, so a frame
  without a poisoned node does no lookup and no allocation.

### §4. What is not drawn is not reached

- **Pointer.** The node's descendants leave input regions and the presented walk through the
  node's empty order, and hit testing, whose walk reads no paint order, through `PaintPoison`:
  the walk hands the node's hit test no child. The node stays hittable: its slot is in its
  parent's order, it drew its fill, and its hit test is its own code, which did not fail. The fill
  lies where the node does, so the walk asks no `hit_test_transform` of it.
- **Semantics.** The semantics walk visits no child of a node in `PaintPoison`, beside its
  placement and `visits_child_for_semantics` skips (`presents_children` and `present_child` in
  `semantics.rs`); the node keeps its own semantics node. A node that enters or
  leaves the table at the commit is marked for a semantics update, so the semantics pass of the
  same frame removes or restores its subtree.
- **Focus.** Keyboard focus and text input belong to the view layer's focus tree, which this
  record does not change (Consequences).
- **Residue.** The residue scan clears an unreached queued entry under a node in `PaintPoison` as
  it clears any other, at debug level: the walk left it out on purpose. A boundary inside the
  hole is not slotted and the composer retires it with its node; it is painted afresh when the
  node recovers.

### §5. The report

`flui-rendering` keeps the panics a pass committed, and the pipeline owner hands them over:

```rust
/// A render object's paint that panicked: the walk filled its box and left its
/// subtree out of the frame.
#[derive(Debug)]
#[non_exhaustive]
pub struct PaintPanic {
    pub render_id: RenderId,
    /// `Inspect::kind` of the render object.
    pub render_object: &'static str,
    pub site: PaintPanicSite,
    /// The payload's text, before the runtime's `FrameFailureDetail` applies.
    pub payload_text: Option<Box<str>>,
    pub internal_invariant: bool,
    /// Where the paint panicked, in a debug build that records it (ADR-0537).
    pub panic_location: Option<PanicLocation>,
    /// The node and its ancestors (`PipelineOwner::tree_context`).
    pub context: TreeContext,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PaintPanicSite {
    /// `paint_raw`, `paint_effects` or the clip resolution of a paint.
    Paint,
    /// `paint_effects` rebuilt for a composited-layer update.
    LayerUpdate,
}

/// The reports committed since the last take, oldest first.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct TakenPaintPanics {
    /// At most `PAINT_PANIC_REPORT_BOUND` (16).
    pub panics: Vec<PaintPanic>,
    /// Those committed past the bound, kept by count only.
    pub unreported: u32,
}

impl PipelineOwner {
    pub fn take_paint_panics(&mut self) -> TakenPaintPanics;
}
```

`flui-runtime` reports each as a kind of its own:

```rust
// in FrameFailureKind
/// A render object's paint panicked; the frame was presented with its box
/// filled and without its subtree.
#[non_exhaustive]
PaintPanic {
    render_object: &'static str,
    render_id: RenderId,
    site: PaintPanicSite,
    message: PanicText,
    internal_invariant: bool,
    /// Where the paint panicked, under the policy that keeps text (ADR-0537).
    panic_location: Option<PanicLocation>,
    context: TreeContext,
    /// Paint panics of the same take past its bound; nonzero only on its last report.
    unreported: u32,
},
```

- **Once per streak.** A report is queued when a node enters `PaintPoison`. A retry that panics
  again queues nothing and logs at debug; a paint that succeeds removes the entry, so the next
  panic is reported again.
- **The drain.** The runtime takes the owner's panics where it takes the widgets' recovered
  panics, once after the whole attempt and outside its catch, so a Tail or Scene unwind after
  paint loses none. It applies `FrameFailureDetail` there, as for a view's recovered panic, so a
  `Redacted` policy keeps no text past the drain. The queue allocates only on the failure path.
- **Disposition.** `Contained`: the frame is presented, and the streak of dropped frames is
  neither counted nor reset.
- **Where it goes.** `tracing` at error, the development agent's journal as the new
  `LogEntryKind::PaintPanic` (`"paint_panic"`, its site and path taken from the report; an older
  reader sees `unknown`), and the embedder's `FrameFailureHandler`.
- **Why a kind of its own.** `RecoveredPanic`'s fields name a view and its lifecycle hook, so a
  render object's panic would be recorded against a view and a hook that did not panic, and the
  agent would journal it as a `ViewPanic`.
- **Every host takes them.** A host that drives an owner takes its reports after each frame
  attempt, success or failure: the UI runtime for its windows, `PluginPipeline::take_paint_panics`
  for a scene plugin, which `flui-hot-reload`'s `app_plugin!` writes where it writes a frame
  error, and the render-object test kit (below). A report no host takes waits in the owner's
  bounded queue.
- **A window's open.** `FirstMount::witness` (flui-app) and `MountWatch::witness` (flui-testing)
  match `PaintPanic` as they match `RecoveredPanic`: a window opened through `Windows` whose first
  frame paints a panic fails its open with `OpenError::Panicked`, as one whose tree panicked
  while mounting does (ADR-0446). Its opener asked for that content and learns that it did not
  mount whole; a window already open keeps running.
- **Test hosts raise it.** `HeadlessHost` and `flui_testing::scenario::Tester` keep each
  `PaintPanic` report they receive, at most `PAINT_PANIC_REPORT_BOUND` with a count of the rest.
  `take_paint_panics()` on each returns and forgets them as
  `PaintPanicSeen { render_object, render_id, site, message: String }`. The next pump of
  `HeadlessHost`, before it frames, and the next verb or the end of a `Tester` raise the first
  one still kept, so a test fails on a paint panic unless it takes it, as `takeException` lets a
  Flutter test. Every `RenderTester` runner without a `try_` form (`run_frame`, `run_to_paint`,
  `run_to_semantics`, `edit_and_run_again`, `FrameRun::pump`) panics on a frame with a paint
  panic as it does on a `RenderError`; `try_run_frame` returns the run, `try_pump` keeps the
  reports of a frame that failed after its paint, and `FrameRun::paint_panics()` lists them.
- **What goes.** `PoisonPhase::Paint` and `PoisonPhase::LayerUpdate` lose their producers.
  `PoisonPhase` is removed, and `RenderError::Poisoned { render_object }` is the panic of a
  `perform_layout`, its only producer left.

### Targets

| Target | Bar | Held by |
|---|---|---|
| One node panics in `paint` beside two siblings; rows: a box, a sliver in each axis direction, the fill of the build under test, `Verbatim` and `Redacted` detail | the frame presented, the siblings drawn, the node's box filled with `error_fill()`, its subtree absent; one report with its kind and id, and its text under `Verbatim` only | `a_paint_panic_fills_its_box_and_presents_the_frame`; the detail rows in the runtime, which applies the policy: `a_paint_panic_report_keeps_its_text_under_verbatim_only` |
| A sibling repaints the boundary every frame, 60 frames | the poisoned node's paint runs once; one report | `a_poisoned_node_is_skipped_when_a_sibling_repaints_its_boundary` |
| A descendant of the poisoned node marks paint every frame, 60 frames | the node's paint runs once; one report; no frame requested by the descendant once it is flagged | `a_descendants_mark_does_not_retry_a_poisoned_node` |
| An own invalidation; rows: `mark_needs_paint`, a cross-thread mark drained, a relayout under new constraints, a composited-layer update, a relocation, `reassemble` | each row paints the node once more; a second panic queues no report, except after `reassemble`, whose clear of the table starts a new streak | `a_poisoned_node_retries_on_each_own_invalidation` |
| An animation marks the node every frame and its paint always panics, 60 frames | 60 attempts, one report | `a_node_marked_every_frame_reports_its_panic_once` |
| A paint that succeeds after a panic, then panics again | the fill gone after the success; two reports | `a_recovered_node_reports_its_next_panic` |
| A layer update whose first target panics, beside a second target | the boundary repainted once; the first target filled and its subtree out, its `paint_effects` run once; the second target's effects current, its flag clear, its next update applied; one report, site `LayerUpdate` | `a_layer_update_panic_repaints_the_boundary_without_the_node` |
| A node three boundaries deep that the pass serves twice (a take-back) | recorder and composer balanced; its paint run once in the pass; the next frame equals one of the tree with the node's subtree replaced by its fill | `a_contained_panic_leaves_the_walk_balanced` |
| A pointer over the hole | hits the node, none of its descendants | `a_hole_hits_only_its_node` |
| The matrix a box is shown through panics as `skip_paint` asks it | the box filled where it lies and hit there, one report, the sibling drawn; whole again once the matrix is, and gone once it is collapsed | `a_matrix_that_panics_leaves_a_filled_box` |
| The accessibility tree over the hole | the node's semantics node, none of its descendants; restored in the frame that paints the node again | `a_hole_leaves_its_subtree_out_of_semantics` |
| A paint-poisoned node's parent offers new constraints | the node is laid out, not served a stand-in | `a_paint_poisoned_node_still_lays_out` |
| 100 nodes panic in one frame | 16 reports, the last with `unreported` 84 | `paint_panic_reports_are_bounded_per_take` |
| A Scene-segment panic in the frame of a contained paint panic | the paint report delivered once; the frame dropped as `SegmentPanic`; its retry reports no second paint panic | `a_paint_panic_is_reported_when_the_frame_unwinds_after_paint` |
| `HeadlessHost` and `Tester` with a panicking painter | the next pump or verb raises it; taken, the test passes | `a_paint_panic_fails_the_test_unless_taken` |
| A window opened through `Windows` whose first frame panics in paint, on both hosts | `OpenError::Panicked` with the text | `a_window_whose_first_frame_paint_panics_fails_its_open` |
| A poisoned node a parent paints twice in the pass that marks it; rows: it paints at both reaches, it paints then panics | both copies drawn and the poison lifted; or the first drawn, the second filled, the node still poisoned and no new report | `a_poisoned_node_that_paints_is_painted_at_each_reach_of_its_pass`, `a_poisoned_node_that_paints_then_panics_in_one_pass_stays_poisoned` |
| A pass that unwinds after its walk; rows: a node caught then failing again, caught then painting, poisoned then painting | the pass reports and poisons nothing; the retry paints the node, reports once at most, and the table and the frame follow the retry | `a_pass_that_unwinds_after_its_walk_leaves_the_retry_whole` |
| A pass that unwinds after its commit, in a residue event | the poison, its report and its semantics marks kept together; the retry's semantics leave the hole's subtree out | `a_pass_that_unwinds_after_its_commit_keeps_its_semantics_marks` |
| A repaint boundary inside a hole, queued in the pass the node panics in | left out of the frame; its entry cleared without a warning; back when the node paints | `a_boundary_inside_a_hole_stays_out_until_its_node_paints` |
| A sliver hole over its child; a box hole of no area; a node whose recording's destructor panics; a removed poisoned node | the child not hit; no fill; the paint's panic reported, the node poisoned, and the destructor's panic out of the release of the frame; the node out of the table | `a_sliver_hole_hits_none_of_its_children`, `a_paint_panic_at_no_area_draws_no_fill`, `a_recording_whose_destructor_panics_keeps_the_paints_panic`, `a_removed_poisoned_node_leaves_the_table` |
| Ten new panics in each of two passes between takes; 20 in one runtime frame; 20 on a test host | 16 reports and 4 counted; the runtime's last report carries the 4, the others 0; the host keeps 16 and its raise counts 19 more | `paint_panic_reports_are_bounded_across_passes`, `a_frame_past_the_report_bound_counts_the_rest_on_its_last_report`, `a_frame_past_the_report_bound_keeps_sixteen_and_counts_the_rest` |
| A paint panic in the window's journal, each site, with and without a path | a `paint_panic` entry with its site, text, path and invariant | `each_kind_of_failure_is_an_entry_of_its_kind` |
| Every `RenderTester` runner without a `try_` form; a frame that fails after its paint | each panics naming the object; `try_pump` keeps the failed frame's report | `every_runner_without_a_try_form_refuses_a_paint_panic`, `a_failed_frame_keeps_its_paint_panics_in_its_run` |
| Each scenario verb after an untaken paint panic; a plugin frame | each verb raises it; the plugin frame presents, hands the report over once, and the frame `app_plugin!` draws takes it | `every_tester_verb_raises_an_untaken_paint_panic`, `a_plugin_frame_whose_paint_panics_presents_and_hands_the_panic_over_once`, `the_plugin_entry_frame_takes_its_paint_panics` |
| A flow whose delegate panics partway | the flow filled, no child drawn or hit; its children back once the delegate paints | `harness_flow_whose_delegate_panics_is_a_hole_until_it_paints` |
| A frame without a panic | 0 allocations and 0 passes added: the counts in `crates/flui-rendering/perf/baseline/` stay as they are | `perf_scaling_a_repaint_inside_a_boundary_costs_the_same_on_any_tree_size`, `perf_the_first_frame_of_1000_rows` |

### Consequences

- Good, because a window keeps running with one broken object, and the failure shows in place as
  a failed build does.
- Good, because the frame, hit testing and the accessibility tree agree on what is there.
- Good, because a node stuck panicking costs one report per streak and one paint attempt per
  change of its own state.
- Good, because the paint walk no longer has an error path, and the failure paths a pass keeps
  are the unwinds it already had.
- Bad, because a frame is presented with part of its content replaced by the fill, which option 1
  never did; a panicking ancestor of the whole window fills the window.
- Bad, because a node stuck panicking stays filled until its own state changes.
- Bad, because a focused node inside the hole keeps its focus and text input, which the focus
  tree owns, while the frame shows the fill.
- Bad, because a window whose first frame paints a panic fails its open, as one with a build
  panic does, though it could have shown the rest of its content.
- Neutral, because `FrameFailureKind`, `LogEntryKind` and `RenderError` change shape, which the
  pre-1.0 rule allows.

### Confirmation

The Targets' tests confirm it (`crates/flui-rendering/tests/paint_panic.rs`, the runtime's
`ui_runtime/frame_failure_paint_tests.rs`, `crates/flui-testing/tests/paint_panic.rs`,
`opened_windows.rs` and `crates/flui-app/tests/runner_windows.rs`), with the `flui-testing`
scenario `a_counter_beside_a_panicking_painter_keeps_updating`, which mounts a panicking painter
beside a counter, keeps the counter updating and takes the one report. Every `RenderTester`
runner without a `try_` form panics on a paint panic and `try_run_frame` and `try_pump` keep it, so a
render object's test sees one unless it asks for it.

A paint panic fails no pass and drops no frame, so the tests of what a pass that fails keeps and
of a dropped frame's retry take other drivers:

- **A pass that unwinds:** `a_paint_pass_that_unwinds_applies_no_patch_and_keeps_the_presented_version`
  (`crates/flui-rendering/tests/boundary_contents.rs`),
  `a_pass_that_unwinds_does_not_downgrade_a_real_repaint_to_an_update` and
  `a_removed_root_retires_the_scene_a_pass_that_unwound_left_unrecorded`
  (`tests/retained_boundary_layers.rs`), `a_paint_that_unwinds_forgets_every_reach`
  (`tests/paint_reach.rs`) and `harness_flow_keeps_hitting_its_last_presentation_after_a_pass_that_unwound`
  (`crates/flui-objects/tests/render_object_harness.rs`) unwind out of the walk through
  `flui_rendering::testing::unwind::unwinds_under`, a `tracing` subscriber that panics on one of
  the walk's events, as `tests/frame_unwind.rs` does.
- **A frame that drops:** the headless host's `tripwire_ui_runtime`
  (`crates/flui-testing/tests/headless_host.rs`) behind
  `a_contained_frame_failure_is_raised_after_the_pump`,
  `a_repeating_frame_failure_backs_off_but_keeps_retrying`,
  `a_single_frame_failure_redraws_without_input`, `a_pointer_move_does_not_bypass_the_backoff`
  and `a_failure_streak_past_thirty_three_keeps_the_one_second_cap`, and `armed_tripwire` in
  `crates/flui-testing/tests/runtime_driver.rs`, panic in the Scene segment through
  `HeadlessHost::fail_frames_while` and `LaidOut::fail_frames_while`. The runtime marks a
  repaint before a dropped frame's retry, so each property of ADR-0258 §6 keeps a frame that
  drops on every attempt without a new mark. `the_runner_sleeps_until_the_failure_retry_deadline`
  (`crates/flui-app/tests/runner_close.rs`) drops its frame through `panics_once_under`, a
  subscriber that panics as the paint pass opens, which the runtime contains.
- **To the contained outcome:** `test_run_frame_contains_a_paint_panic`
  (`crates/flui-rendering/src/pipeline/owner.rs`),
  `a_panicking_descriptor_under_a_repaint_fills_its_box_once`
  (`crates/flui-rendering/tests/effect_descriptor_poison.rs`),
  `harness_custom_paint_unbalanced_save_reports_a_paint_panic`
  (`render_object_harness.rs`) and the scenario tester's
  `a_panic_in_the_replacing_frame_is_the_failure_and_poisons_the_tester`
  (`crates/flui-testing/tests/tester_scenario.rs`).

## Pros and cons of the options

### 1. Discard the frame

- Good, because no partial frame is ever shown.
- Bad, because one object stops the window, its retry spins at the backoff cap, and input acts
  on a tree the frozen frame does not show.

### 2. Leave the subtree out

- Good, because nothing the failed paint would have decided is drawn, at no cost on a healthy
  frame.
- Bad, because alone it is invisible in release and blanks a window under a failed ancestor.

### 3. The boundary's last content

- Good, because no hole is seen.
- Bad, because healthy content under the boundary freezes, and the rewind is deep.

### 4. The error fill

- Good, because the failure shows in place, as a failed build does, in debug and release.
- Bad, because it adds a drawing to the walk, a fill whose colours move down from
  `RenderErrorBox`.

### 5. Own ink only

- Good, because the children of a panicking decoration stay on screen.
- Bad, because it draws children without the clips, transforms and selection the node's paint
  gives them.

### 6. The last committed fragment

- Good, because the node shows what it drew before.
- Bad, because it keeps a fragment per node per frame on the healthy path, has nothing for a first
  paint, and shows content the node's current state contradicts.

## More information

Flutter, at `flutter/flutter@493b58a7f9` (tag 3.50.3):
`packages/flutter/lib/src/rendering/object.dart:3582-3591` (the paint catch),
`:2231-2253` (`_reportException`);
`packages/flutter/lib/src/foundation/assertions.dart:1024-1043` (the first error in full, then a
line each); `packages/flutter_test/lib/src/binding.dart:1641-1646,1725-1731` (`takeException`
and the failure at the test's end).

The decision is revisited if an application needs a fill of its own for a failed paint, as
`ErrorView` is configurable for a failed build: that hook would be a render-level one, since the
frame has no build left in which to place a view.
