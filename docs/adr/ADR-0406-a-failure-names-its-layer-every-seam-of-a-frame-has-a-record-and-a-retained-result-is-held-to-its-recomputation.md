# ADR-0406: A failure names its layer: every seam of a frame has a record, and a retained result is held to its recomputation

- **Status:** Accepted (2026-11-30)
- **Superseded-by:** [ADR-0521](ADR-0521-a-render-object-writes-its-layout-once-and-a-question-about-its-size-runs-the-same-body.md)
  for §4 only where it names `check_predictions`
- **Date:** 2026-11-30
- **Revised:** 2026-12-24 (a frame has no compositing phase, [ADR-0529](ADR-0529-a-frame-has-no-compositing-phase.md)); 2027-01-01 (Confirmation names `crates/flui-native/tests/native_recording/mod.rs` directly)
- **Related:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (the tester and `Frame` this record adds reads and one verb to, and the renderer seam of its §6,
  to which §5 adds; its `Settled`, its end checks
  and their order stand as they are);
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (the
  retained scene, whose content §3 compares; its §11 holds damage by containment and is a
  different check); [ADR-0393](ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)
  §1 (the reassemble §3 runs); [ADR-0243](ADR-0243-one-testing-kit-per-layer.md) (one kit per
  layer: each record is its layer's kit's);
  [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (the files that hold a scenario's counts, where §5 puts the raster side's);
  [ADR-0006](ADR-0006-c-ir-record-replay-seam.md) (the Command IR between the engine's two steps);
  [ADR-0215](ADR-0215-input-recording-and-backend-conformance.md) (the recordings §5 finds a
  host's fault with);
  [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  (where §6's rule is held);
  [ADR-0081](ADR-0081-workspace-tiers-and-reach-facts.md) (the tiers that place §5's traits)
- **Revised:** 2026-12-01 — the `Semantics` record is the semantics tree the pipeline assembled
  (`flui_rendering::testing::seam::semantics`), held while the window's semantics are on, not the
  agent's outline, which prints ids the process mints and no geometry; `FrameCapture::write`
  replaces the capture a directory holds and refuses a directory that holds anything else.
  2026-12-23: the lane that runs the readbacks on GL (§5) is the full lane, not every run of main.
  2026-12-30: a run may ask every test's end for the recomputation (§3)
- **Sources:** `flutter/flutter@3.50.1` (commit `ae9b586f`) `packages/flutter`,
  `packages/flutter_test`; cited inline

## Context and problem statement

A frame is computed in steps: the element tree, each render object's configuration, layout,
paint, semantics, the retained scene, the engine's recording of that scene, pixels. A test of a
widget fails at the top of that chain, and its cause is as often below it, in the engine or in the
host that fed the frame its input. At `af8d59a`:

| Fact | Evidence |
|------|----------|
| The tester reads four of those values, each alone | `Frame::report`, `geometry`, `draw_list`, `layers` (`crates/flui-testing/src/frame.rs`) |
| Its draw list and its layers are both read from the presented scene, so nothing reads what paint produced apart from what the scene retained | `Frame::draw_list` and `Frame::layers` over `host.sink()` (`frame.rs:126-147`) |
| A failed step reports the window's outline and its journal, and nothing below the element tree | `Diagnosis` (`crates/flui-testing/src/scenario/error.rs:256`) |
| No test of a tree holds a retained result to its recomputation | ADR-0304 §11 holds a scene patch's damage, by containment, in `flui-layer`'s own tests |
| The recomputation exists: a reassemble renews the scene, rebuilds every element and makes all four pipeline marks | `PipelineOwner::reassemble` (`crates/flui-rendering/src/pipeline/owner/reassemble.rs`), `PresentationState::reassemble` (`crates/flui-runtime/src/presentation.rs:1110`) |
| That reassemble sets the layout flag on every node itself, past the invalidation walk, so it does to each node what the walk does besides: it discards the node's layout cache and lifts its layout poison | `PipelineOwner::reassemble`; the walk is `commit_needs_layout` (`crates/flui-rendering/src/pipeline/scheduler.rs`); Flutter's `reassemble` goes through `markNeedsLayout`, which clears the box's cache (`flutter/flutter@3.50.1 rendering/object.dart:2033`, `rendering/box.dart:2861`) |
| The engine computes a frame in two steps with a typed value between them, and no test above the engine reads it: the painter records a Command IR, and replay turns it into render passes | `record::command_ir::{DrawItem, DrawRun}`, `pub(crate)` (`crates/flui-engine/src/record/command_ir.rs:830`, `:1342`); `crates/flui-engine/ARCHITECTURE.md`, "Record/replay boundary" |
| A headless window mounted without a renderer has its frames drawn by nothing: its sink keeps the scene. The capture that runs a window slot's frame protocol and reads it back is the engine's own, for its own tests | `HeadlessSink` (`crates/flui-testing/src/host/sink.rs:22`); `RetainedCapture`, `cfg(test)` (`crates/flui-engine/src/tests/retained_capture.rs`) |
| What the raster side did for a frame reaches the frame's record only from a window a raster backend draws | `flui_foundation::RasterCounters` (`crates/flui-foundation/src/raster_counters.rs`), carried by `FrameSettlement::counters`, `FrameSnapshot::raster` and `FrameReport::raster`; `RetainedCapture::counters` (`crates/flui-engine/src/tests/retained_capture.rs`) |

The defects reviews find most often here are a copy of state that misses its source and a mark
that was not made ([`AGENTS.md`](../../AGENTS.md), "Recurring defects"). Both are invisible at the
layer that holds them and show as a wrong widget several layers up.

Which instrument tells, from a failed test, which layer is at fault, and what keeps the fault from
returning?

## Decision drivers

- The reader of a failure is usually an agent: an attribution a program computes is used, one
  that needs a person to read three dumps is not.
- A retained result is correct only if it equals its recomputation.
- No process-global state, and the frame path stays synchronous
  ([`AGENTS.md`](../../AGENTS.md), "Rules a reader holds").
- A release binary, and a scenario a perf file holds, pay nothing for a diagnostic.
- One kit per layer; the tester composes the kits and owns no layer's knowledge.
- A change to the pipeline crates closes an item of `docs/gaps.md`, fixes a defect,
  restructures inside accepted decisions or carries an ADR ([`AGENTS.md`](../../AGENTS.md), "Working
  here"): what this record adds to them is test support, one defect fix (§3) and one rule moved
  to its seam (§5).

## Considered options

1. Keep each layer's own tests, and find the layer of a failure by reading.
2. Flutter's form: text dumps on demand and global debug switches.
3. The `tracing` event stream as the record: every layer emits events, a test compares streams.
4. A record at every seam, compared by a program (§1, §2).
5. Hold a tree to its recomputation: after a reassemble every record is what it was (§3).
6. Hold each retained value to its recomputation in place, at the node, whenever it is used.
7. A second, reference implementation of each layer as its oracle.

## Decision

Chosen options: 4 and 5, with contracts (§4) for what neither can state. Each answers a different
failure, and none answers all of them:

| The failure | What names the layer |
|-------------|----------------------|
| A stale retained result or a mark not made | §3: in the failing run where the test calls `recompute`, otherwise by one more run of the same commit |
| An output no input allows (a size outside its constraints) | §4, in the failing run |
| A value that changed between two runs: two commits, two feature sets, two adapters | §2, which needs the second run |
| A frame whose scene is right and whose pixels are not | §5: the engine, and which part of it |
| A cost that moved below the scene | §5: the raster counts of the scenario, and the engine's own perf target |
| A failure on a device that the headless host does not show | §5: the host, and which part of it |
| A value that was never right, in a new test | nothing computes it: the capture is read against the test's expectation, top down |

### §1. A seam has one record, produced by the kit of the layer that computes it

```rust
// flui_testing::frame
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Seam { Build, Configuration, Layout, Paint, Semantics, Scene, Raster, Pixels }

impl Seam {
    /// The seams this one is computed from.
    pub fn reads(self) -> &'static [Seam];
}
```

| Seam | Record: one line a node | Computed by | Read from | Reads |
|------|-------------------------|-------------|-----------|-------|
| `Build` | each element's view type and depth | `flui-view`, from the views an application wrote | the element tree, `flui_view::testing` | nothing |
| `Configuration` | each render object's type, depth and own fields (`Inspect::inspect`), which no layout writes | the element that owns it | the pipeline's snapshot, `flui_rendering::testing::inspect::render_snapshot` | `Build` |
| `Layout` | each render object's constraints, size or sliver geometry, offset, and what its layout computed beyond them (`inspect_layout`): every fact of the node but the dirty flags it owes | the render object's layout | the same snapshot | `Configuration` |
| `Paint` | each repaint boundary's commands, in the boundary's own coordinates | the render objects' paint | the content the pipeline keeps for its frame node and for each boundary it published, `flui_rendering::testing::seam::paint` | `Configuration`, `Layout` |
| `Semantics` | each semantics node's depth, what its configuration says (role, names, states, actions) and its transform and rect, which hold no id | the semantics phase | the semantics tree the pipeline assembled, `flui_rendering::testing::seam::semantics` | `Configuration`, `Layout` |
| `Scene` | the presented scene: its layers by depth and its commands placed in the window | `flui-layer`, driven by the presentation in `flui-runtime` | the scene the window's sink was presented: the snapshot of its layers and its `DrawList` | `Paint`, `Layout` |
| `Raster` | the Command IR of the scene drawn whole: each draw item in the order it is drawn, a group's contents under it, a segment's runs by kind and count and each run's instances with their values | `flui-engine`'s recording (`FramePainter`, `DrawBatcher`) | `Present::present_recorded` (§5) | `Scene` |
| `Pixels` | the image the window's renderer keeps, a line a row of device pixels: what a window would show, its motion at rest | `flui-engine`'s frame protocol: what it kept, its replay, its shaders and the named adapter | `Present::kept` (§5) | `Raster` |

A record states what a frame is, never how it was reached: it holds no address, no id a process
mints, no count of work, no damage and nothing of the frame before it. A node is named by its
place in the walk, so two mounts of one view in two processes print the same record, and so do a
frame reached by patches and the same frame painted whole. A fact about the path to a frame (what
was laid out, patched, recorded or replayed) is a count of `Frame::report`, where ADR-0396 holds
it.

The `Raster` record is absolute by how it is taken: a renderer that kept nothing draws the
presented scene whole, and prints what it recorded on the way. It holds no buffer offset, atlas
position or texture id, which depend on what was drawn before. So a glyph is told from another only
by its quad, and the part of an image a quad shows and the curves of a path are read in `Scene`,
not there; so is what the replay reads from the scene itself: the texels of an image, the camera,
lights and meshes of a 3D scene. The quads by which a pass shows the glass drawn before it are
chosen as the frame is lowered, after the record. What the frames of the window's own renderer
recorded and what they replayed are counts (§5).

`Configuration` is a seam of its own because it is where a widget's mistake lands: a view that
builds the wrong padding leaves `Build` equal and `Configuration` different, and is told apart
from a layout that computes the wrong size from the right padding.

The input a window applied is not a seam of a frame. It is a history, not a value of one frame,
and ADR-0215's recording holds it; §5 says how it finds a fault in the host.

Counterparts in Flutter 3.50.1: `debugDumpApp` (`widgets/binding.dart:1986`), which prints each
widget with its properties; `debugDumpRenderTree` and `debugDumpLayerTree`
(`rendering/binding.dart:758`, `:775`); `debugDumpSemanticsTree` (`:815`). Flutter prints each for
a person and holds none as a value; FLUI compares them, which a dump with object hashes in it does
not allow.

### §2. A capture is the records of one frame, and two captures name the seam where they part

```rust
impl<S> Frame<'_, S> where Headless<S>: Target {
    /// The record of every seam this frame can read, as the tree stands after the owner turn
    /// that lent the frame (ADR-0400 §4).
    pub fn capture(&self) -> FrameCapture;
}

impl FrameCapture {
    /// What the frame was taken on and at: the window's logical size and scale, its platform
    /// convention, whether it was settled, the step of the tester's journal and the number of
    /// the frame, the seams held, and the adapter where `Pixels` is held.
    pub fn taken_on(&self) -> &CaptureHeader;
    /// The seams this capture holds, in the order of the frame.
    pub fn seams(&self) -> &[Seam];
    pub fn record(&self, seam: Seam) -> Option<&str>;
    /// The seams whose records differ while every seam they read is equal in both.
    ///
    /// # Errors
    ///
    /// [`NotComparable`] when the two were taken on windows of another size or scale.
    pub fn divergence(&self, other: &FrameCapture) -> Result<Divergences, NotComparable>;
}

#[non_exhaustive]
pub struct Divergences {
    pub blamed: Vec<Divergence>,
    /// The seams one capture holds and the other does not, which were not compared.
    pub absent: Vec<Seam>,
}

#[non_exhaustive]
pub struct Divergence { pub seam: Seam, pub line: usize, pub ours: String, pub theirs: String }
```

A capture exists where a `Frame` does, on `Tester<Headless<_>>`, and holds the seams that depth
reads: `Semantics` only while the window's semantics are on, `Raster` and `Pixels` only at a window
mounted with the renderer (§5). Lending a `Frame` is one owner turn that presents no frame
(ADR-0400 §4); a capture a test asks of the frame is taken after it. The capture a failure
writes is taken with no turn, as below.

`divergence` blames a seam when its record differs and the records of the seams it reads do not.
`Seam::reads` is the table above, and one test holds it to the code in both directions
(`a_planted_change_moves_its_seam_and_its_readers`): for each seam, a change planted in the layer
that computes it moves that seam's record and no record outside the seams that read it, directly
or through another; and every edge of the table is shown by a row whose planted change moves the
reader. An edge the table lacks fails the first half, one it has without cause fails the second.

**Where a capture is written.** Off `wasm32`, `FrameCapture::write(&self, directory)` removes the
capture the directory held (its header and the seam files that header lists) and writes the header and one text file a held seam, and refuses a
directory that holds anything else, which it leaves as it was; `FrameCapture::try_read` reads
the seams the header lists and refuses a directory that holds an entry the header does not.
With the variable `FLUI_TEST_CAPTURE` naming a root, the tester writes to
`<root>/<package>/<binary>/<test>/<tester>/<step>/`:

- `<package>` is the package whose test runs, as cargo names it to the run (`CARGO_PKG_NAME`),
  and `<binary>` the running test binary's name without the hash cargo appends, so two crates'
  tests of one name write apart, their binaries' names alike or not;
- `<test>` is the running test's name with `::` replaced by `.`, which no test name holds;
- `<tester>` counts the testers that test mounted, from 1, and the first of them empties
  `<root>/<package>/<binary>/<test>/` when it is mounted, so that directory holds one run of the
  test, a run that writes nothing included;
- `<step>` is the step of the tester's journal the capture was taken at, so the same step of two
  runs is the same path under two roots and `diff -r` sets like against like.

A name is taken only when it is one plain component of a path; otherwise, as with no package,
no binary name or no test name, the tester writes nothing and says which name it lacks, so the
directory a first tester empties is always its test's, under the root. The process's main
thread is no test's: libtest runs each test on a thread named for it, and a doctest or a
`harness = false` target runs on `main`, which names nothing. When the first tester cannot empty
the test's directory, every tester of that test is refused with the same reason, so no capture
lands beside an earlier run's.

The tester writes a capture in one of two ways, each answered in the step's `Diagnosis` with a
typed outcome: written at a path, refused at a path with the file system's reason, no frame on
this connection (`AppRun`, `Driver`, a window whose test has ended), a name the run lacks,
capture off, no files on this target, or a write that panicked. The frame a step raises at is
written through the connection's one hook, which reads the trees as they stand with no owner
turn; a parted recomputation writes the two captures it already took and compared. Writing runs
no code of the application's, and it runs contained after the failure is built: a write that
panics is the outcome `panicked`, so a raise records the same failure with the variable set as
without it.

- The panicking form of a verb writes before it raises, so the thread is not unwinding. The
  frame is the one presented when the verb raised: the frame the verb refused, or for `checks`
  the frame at the end of its body, which is later than a soft failure the body acted after, and
  the header's step says which.
- A `recompute` that parts writes both captures it compared: the settled frame at `<step>/` and
  the recomputed one at `<step>.recomputed/`, both headers naming the recomputation's step. The
  diagnosis names the first, and `TestError::Stale` the second.
- A `try_` error writes nothing, since the test may expect it; the test can ask
  `t.frame().capture()` itself.
- With `FLUI_TEST_CAPTURE_EVERY` set as well, a step that returns writes its capture too: the run
  of a commit that passes, which is what a failing run's step is compared with. A step that
  returns inside a `Tester::measure` window writes nothing there, so the window counts none of
  it, and the window's last step, when it returned, writes its capture once the window closes,
  the window's panic included. A step that began after it, a call through the connection or a
  lent frame lets it go, since the frame at the close may not be the one it returned with.
- A frame that panicked is not captured: the panic unwinds out of the pump with no frame
  presented, and what a tester's `Drop` could read then is half the failed frame and half the
  one before it.

A tester's end writes nothing: ADR-0400 §7's checks and their order are as they were. With the
variable unset no file is written. `flui test` sets it, unless the caller did, to
`<target>/flui-captures/<revision>`: the commit's abbreviated hash, with `-dirty` when tracked
files differ from it, and `worktree` outside a git work tree, so the runs of two commits are two
roots and a second run of one commit replaces the first test by test. `flui test --capture
<filter>` sets both and refuses to run without a filter: a capture of a tree of 5 000 render
objects was measured at 65–80 ms, so every step of a whole suite is not captured by default.

Counterpart: `showAppDumpInErrors` (`flutter_test/lib/src/binding.dart:1681`), which adds
`debugDumpApp` to a failure's text. FLUI writes every seam, to files, because the cause is rarely
in the tree the test looked at.

### §3. A tree is held to its recomputation by a reassemble

```rust
impl<S> Tester<Headless<S>> where Headless<S>: Target {
    /// Settles, captures, reassembles the window (ADR-0393 §1), settles, captures again, and
    /// panics where the two captures part.
    #[track_caller]
    pub fn recompute(&mut self) -> Recomputation;
    /// # Errors
    ///
    /// `TestError::Stale` with the divergences, and the errors of `settle`.
    pub fn try_recompute(&mut self) -> Result<Recomputation, TestError>;
}

#[non_exhaustive]
pub struct Recomputation {
    /// The seams both captures held and the comparison found equal.
    pub held: Vec<Seam>,
    /// The frames the reassemble presented; never zero.
    pub frames: std::num::NonZeroU64,
}
```

The recomputation is the reassemble a hot reload runs, through the command a reload sends
(`UiCommandSender::request_reassemble`): it renews the scene so that the next frame paints from
the root, rebuilds every element with its state kept, and marks layout, paint
and semantics on every render object. It is one existing path, so no layer gains a second way to
discard what it kept.

`recompute` sees a retained result only if the reassemble discards it: one the reassemble keeps
is equal in both captures. So the rows below are a list of what the reassemble must discard, and
each is held by a planted case. The layout cache is among them: `PipelineOwner::reassemble` sets
the layout flag on every node directly, not through the invalidation walk that clears a node's
layout cache on its way up, so it clears each node's cache itself, and a memoized intrinsic, dry
layout or baseline does not outlive a hot reload. Flutter's `reassemble` goes through
`markNeedsLayout` (`rendering/object.dart:2033`), which clears the box's cache
(`rendering/box.dart:2861`).

At a window mounted with the renderer the engine is recomputed with the tree: the second
capture's `Pixels` are the scene drawn whole by a renderer that kept nothing (§5).

A tree with no stale result presents, after it, a frame whose every record equals the settled
frame's. Where one does not, §2's rule names the layer:

| What differs, with the seams it reads equal | The defect |
|---------------------------------------------|------------|
| `Build` | a `build` that is not a function of its inputs |
| `Configuration` | an element that did not rebuild when what it reads changed, or did not hand its render object the new value |
| `Layout` | a layout mark not made, or a layout cache that outlived its input |
| `Paint` | a paint mark not made |
| `Semantics` | a semantics mark not made |
| `Scene` | a scene node the patch left stale |
| `Pixels` | what the engine kept (§5): a recording replayed after its content changed, or a partial frame whose damage left a changed pixel as it was |

`recompute` is a verb of the tester, not of `Settled`: it presents frames, so it ends any
`Settled` the test held. It changes the tree it checks: after it the window holds a frame
computed whole, whether the comparison held or parted, and a test that goes on calls `settle`
again and reads no incremental path until its next change. A window that presents no frame for
the reassemble (it is hidden) is refused with `TestError::NotRecomputed`, not passed. The verb
can be called at any step of a test, which is how a result that is stale between two steps and
repaired by a third is caught.

A test that failed without calling it names no seam by itself: the stale result is named by one
more run of the same commit with the verb before the failed step, and no second commit is needed.
A tester's end does not call it: at the end of every test it takes `flui-cupertino` 1.65 times as
long, past the 1.25 the spec allows, and a test that fails a build on purpose or builds a new focus
node would need a refusal of its own. With `FLUI_TEST_RECOMPUTE` set, to anything but an empty value,
the end of every headless tester makes the comparison as a check of its own, `recompute`, which a weekly
run over main asks of the suites of the three widget crates.

No counterpart in Flutter: `debugCheckIntrinsicSizes` (`rendering/box.dart:2657`) recomputes one
cache, the intrinsics. The departure is an addition a retained pipeline needs; it changes nothing
an application author writes.

### §4. A layer's contract is checked where its output is committed

A contract states what a seam's value must be whatever produced it. `BoxProtocol` checks a
committed size against its constraints and for finiteness, in every build, as
`RenderError::InvalidGeometry`. A contract added from here on is one of two kinds:

- O(1) a node: it runs under `cfg(debug_assertions)` where the output is committed and reports
  its layer's typed error naming the node. It is production code of its crate, so in a pipeline
  crate it waits for the rule of "Working here" to open that crate.
- More than that: it is a function of the layer's kit that a test of a render object calls,
  behind `testing`. The first, `flui_rendering::testing::check_predictions`, holds what a box
  predicts about itself to what it lays out: its
  intrinsic sizes, its dry layout and its dry baseline, under the constraints of the layout. Its
  queries bypass the layout caches, so that turning the check on changes neither which marks
  escalate nor what a scenario counts. Flutter's `debugCheckIntrinsicSizes` holds the same three
  (`rendering/box.dart:2657`, the dry layout at `:2755`, `_debugVerifyDryBaselines` at `:2780`)
  and bypasses its cache the same way: `shouldCache = !RenderObject.debugCheckingIntrinsics`
  (`:1600`).

A kit function is not on for every mount: the catalog of render objects
(`render_object_harness`) and the tables of a render object's own tests call it.

### §5. The engine and the host are named at the frame's two ends

**The engine.** It computes a frame in two steps with the Command IR between them (ADR-0006), and
it keeps two things from one frame to the next: the recordings of chunks that did not change, and
the image a partial frame draws its damage over (ADR-0304 §9). A headless window presents to a
sink that draws nothing unless the test mounts it with a renderer.

ADR-0400 §6 gives the kit one seam to the engine, `Rasterize`: a layer tree in and pixels out, by
a renderer that keeps nothing between two calls. It stands, and `Settled::golden` compares its
image as before. Beside it stands `Present`, the renderer of a window:

```rust
// flui_layer::testing, re-exported by flui_testing::frame
pub struct RasterImage { pub width: u32, pub height: u32, pub rgba: Vec<u8> }

/// The scene, the damage `RasterBase` composed for it and the external
/// textures with a new image.
pub struct WindowFrame<'a> {
    pub version: &'a SceneVersion,
    pub damage: DamageRegion,
    pub textures: &'a TextureUpdates,
}

/// The renderer of one window, which keeps what a window's renderer keeps.
pub trait Present {
    /// Draws one frame over the kept image through the engine's frame protocol, and returns what
    /// the raster side did for it.
    fn present(&mut self, frame: WindowFrame<'_>) -> Result<RasterCounters, RasterizeError>;
    /// Draws one frame as `present` does, and returns the Command IR recorded for it, printed:
    /// the `Raster` record, asked of a renderer that kept nothing.
    fn present_recorded(&mut self, frame: WindowFrame<'_>) -> Result<String, RasterizeError>;
    /// The kept image: the `Pixels` record.
    fn kept(&self) -> Result<RasterImage, RasterizeError>;
    /// The adapter, which a capture's header names (`CapturedRenderer::Drew`).
    fn adapter(&self) -> RasterAdapter<'_>;
}

// flui_testing::scenario
impl TestWindow {
    /// Draws the window's frames with a renderer `open` opens for its size in device pixels.
    pub fn drawn_by(
        self,
        open: impl Fn((u32, u32)) -> Result<Box<dyn Present>, RasterizeError> + 'static,
    ) -> Self;
}
```

- **Where the traits live.** `flui-testing` is in tier K, above `flui-engine`'s tier R, and tier K
  may not reach the engine; the engine may not name a crate above it (ADR-0081). So both traits
  are declared in `flui_layer::testing`, whose types they speak and which both crates name, the
  kit re-exports them, and `flui-engine`'s `testing` feature implements them.
- **The engine draws a test's window by a path an application has.** `Present` is implemented over a
  standing image (`SlotTarget::Standing`, ADR-0554 §5) of a context on a device the renderers share
  (ADR-0554 §6): `flui_engine::testing::WindowRenderers` opens them, and
  `flui::testing::golden::window_renderer` hands them to `drawn_by`. The image is drawn by the plan of a
  window whose surface cannot be copied from, and where the scene draws nothing it has the scene's
  background, where an application's standing image is clear. Its fills are drawn as tiles however
  many they are: the route ADR-0515 chooses at a whole frame and keeps through the partial ones
  after it is state of the window, by which an image kept and one drawn whole would part at every
  edge with nothing stale. A path drawn from triangles all the same (`Paint::shares_edges`, or one the
  tiles refuse) keeps the mesh flattened at its first scale over a sixteenth of an octave, so while it
  is scaled its edges may still part by that. A frame the engine drew around a panic (ADR-0540) is
  refused, where an application's window shows it. The capture of the engine's own readbacks
  (`RetainedCapture`) stays `cfg(test)`: it is a second copy of the slot around the frame
  protocol, so a test through it would not reach the slot an application's frame goes through. What a
  surface adds (acquiring, the copy into it, the present, stripes in text, headroom, the opaque
  colour of a transparent background) stays with `window_present` and the engine's readbacks.
- **The cold frame is drawn by a window's renderer that kept nothing.** `open` answers a renderer
  that has kept nothing at every call: one for the window, one for each frame computed whole, which
  is given the scene, full damage and every texture's newest image. Both run the frame protocol, so
  the two images differ only by what one of them kept, and a scene with external textures compares
  like any other, which `Rasterize`, given a layer tree alone, could not draw. The two share the
  device and nothing else: a capture, a golden or a `recompute` between two frames changes neither
  the next frame's counts nor its kept image.
- **The record is of a frame that was drawn.** The text is printed as the frame's recording is handed
  over to be lowered, once the fills have their route and the runs are joined.
  A `Rasterize::record` beside the pixels would record a layer tree by a second path, without
  the textures and without the frame protocol. `Frame::capture` at a window with a renderer opens one
  for the record. A recomputation takes none: both of its captures would record one scene from
  nothing.
- **One rule for a frame's damage.** A window mounted with the renderer has a sink that keeps an
  image, and `FrameSink`'s contract gives every such sink one rule, `flui_layer::RasterBase`.
  `RasterBase::damage_for` answers what the publication damaged, the users of the frame's texture
  updates and the threshold over both, so every host and the kit's sink compose a frame's damage
  with one function. What a host does when the device does not show a frame (a stale surface, a
  lost device, a dead executor) stays its own, and
  `flui-app`'s tests hold it: under a headless test run the engine's frame protocol and the
  base's rule, not the host.
- **Motion is drawn at rest.** `present` draws a frame with its motion tracks where they come to rest, so an
  image does not depend on the clock and one with an endless track compares too. What a track draws
  on its way is the executor's, which its own tests hold.
- **Counts by frame.** `present` returns the counts of its frame, and the frame's report carries them
  (`FrameReport::raster`).
- **A renderer that fails** leaves the capture without `Raster` and `Pixels` and its header with
  the reason (`CapturedRenderer::Refused`), and `recompute` answers `TestError::NotDrawn`: a frame
  that did not draw is not one that compared equal. The next frame is drawn whole by a renderer
  opened anew. A test for a host with no adapter mounts its window without `drawn_by`.

`recompute` at such a window recomputes the engine too: the second capture's `Pixels` are the cold
frame's. The engine's part of a failure is then one of four rows:

| What is seen | Where the defect is |
|--------------|---------------------|
| `recompute` parts at `Pixels` alone | what the engine kept: a recording replayed after its content changed, or a partial frame whose damage left a changed pixel as it was |
| Two captures: `Scene` equal, `Raster` different | the recording: the dispatch of a layer or a command, batching, the lowering of a clip or an effect into draw items |
| Two captures: `Raster` equal, `Pixels` different, and `recompute` holds in both | the replay or a shader; where the two were taken on two adapters, the adapter |
| A frame's raster counts (`FrameReport::raster`) moved and its other counts did not | the engine's work for a frame: what it entered, culled, recorded and replayed, and the context's pipelines built and recordings evicted since the previous report |

The third row's adapter question is asked of a second backend. The pull-request lane runs the
engine's readbacks on Vulkan, and the full lane runs them on GL as well
(`.github/workflows/ci.yml`, "GPU readbacks on GL"; `gh workflow run CI --ref <branch>` for a
branch, `WGPU_BACKEND=gl` on a desk). Both are Mesa's software rasterizers: a frame both get wrong
in the same pixels rules out one backend's translation of a shader, not a fault the two share,
and a device's adapter is a run on that device.

The fourth row is cost. `flui_foundation::RasterCounters` holds the counts of the path to a
frame. The sink hands them over as the frame settles (`FrameSettlement::counters` for a frame it
queued, `FrameSink::take_raster_counters` for one it presented inline), the runtime records them
on the frame's `FrameSnapshot::raster` and its `frame_telemetry` event, and `FrameReport::raster`
copies them for the frame a pump settled, none for a pump that settled none. A headless window
mounted with a renderer reports what its `present` answered, but not the cost of a frame drawn
again for textures a reload brought after it, and one without a renderer reports none unless a
test hands its sink counts of its own
(`HeadlessHost::report_raster_counters`). A frame's own counts (the walk, the recording, the GPU
work) are the sum of its passes. The pipelines compiled on the frame path and the recordings the
cache evicted are the work of the painter every window of a GPU context shares: a delivered
report carries that work since the previous delivered report on the context, from any window,
and a frame that fails, is skipped or is not shown, or a scene drawn outside a frame, adds to the
next report. The two timings (`inbox_wait_us`, `raster_cpu_us`) and `FrameReport::gpu_time` are
measurements, not counts. `FrameReport::counters` lists the work counts of a window a renderer drew
after the frame's own, so a perf scenario over such a window holds them in one file, and a failed
hold names the ones that moved under the raster section; a window with no renderer lists none. Such
a scenario holds counts only, since the heap and the instructions of a window that renders include
the driver's. `flui-engine`'s own `perf` target (ADR-0396 §5) holds the same keys for scenes with
no render object above them, drawn through `WindowRenderers`; it holds no heap or instruction count
of a recording.

A defect found by any row is pinned in `flui-engine` (§6). Three of its oracles stand: the CPU
model of the blender (`blend_oracle.rs`), the analytic coverage reference (`crates/flui-engine/src/tests/aa_oracle.rs`),
and a caching capture against a cold one, by pixels and by the IR's bytes
(`a_repainted_boundary_replays_the_chunks_that_did_not_change`,
`a_cached_chunk_replays_the_command_stream_it_recorded`). A fourth is added: a golden corpus of
the engine's own primitives over the holder of ADR-0400 §6.

Counterparts in Flutter 3.50.1: `CanvasCompareTester`
(`engine/src/flutter/display_list/testing/dl_rendering_unittests.cc:910`), which renders each
operation directly and through a display list, under transforms, clips, save layers and paint
attributes (`:940-945`), and `impeller/golden_tests`. Flutter's widget tests draw no pixels of the
engine's between two goldens; the departure is what a renderer that keeps recordings and an image
across frames needs.

**The host.** Its input is a history, and two existing recordings split the path from a platform
event to a frame (ADR-0215): the native recording holds what the platform sent and what the
backend made of it, the input recording holds the `HostInput` the runtime applied. A failure seen
on a device is replayed on the headless host from its input recording, and the device's outline
is the one its agent answers once the window has settled after the recording's last row:

| The replay | Where the defect is |
|------------|---------------------|
| is refused (`RecordingError::NonReplayable`: the recording redacted the text it would type) | not found yet: the session is recorded again with `Privacy::KeepText` |
| fails the same way | above the host, and the seams name it; or in the rows themselves, where the native recording of the same session shows a row its platform events do not warrant: the backend's translation |
| passes, and the device's outline differs from the outline the replay's agent answers | host state the recording's header does not restore |
| passes, and the outline is the replay's | below the scene on that device: its surface, its adapter or the engine's backend there, which the readback suites run on that platform hold |

A translation defect is pinned in `flui-native` as a native recording golden or a row of the
conformance table (`run_backend_conformance`), which every backend runs, the headless one
included. This half builds nothing: it is the order in which instruments ADR-0215 already holds
are used, written in `docs/testing.md`, and no gate of the spec claims it.

### §6. A fix is pinned in the crate of the line it changed

The regression test of a defect is a test of the crate that owns the fixed line, through that
crate's public API or its kit, and reaches the line with no layer above it mounted. Its input is
the record of the seams the layer reads, taken from the capture of the failure. Where the
behaviour an application saw was pinned by no test, a scenario of the widget is added as well, not
instead.

[The rules for tests](../agents/tests.md#rules-a-reader-holds) state it, and the readers of "Before a
merge" hold it (ADR-0371): the mutation run over the change's own lines shows that some test fails
without the fix, and a reader checks that the test is the fixed crate's own.

### Consequences

- Good, because a stale result or a mark not made is named, with its node, by a run of the
  failing commit alone.
- Good, because two runs are compared by `diff`: two commits, two adapters, two feature sets.
- Good, because a window mounted with the renderer runs the engine's frame protocol under the
  test, what it keeps between frames included, so an engine defect shows in the test of the
  widget and is named as the engine's.
- Good, because a widget's wrong configuration and a render object's wrong layout land on
  different seams.
- Bad, because a value that was never right is named by nothing: the capture shortens the read,
  it does not replace it.
- Bad, because a record is a projection. A defect in state no record prints is blamed on the
  first seam where it shows, and one that shows in none is not found.
- Bad, because the recomputation shares every formula with the incremental path: it finds what
  was not recomputed, never what is computed wrongly.
- Bad, because the engine's `Raster` and `Pixels` exist only where an adapter does: a run without one
  neither and names the engine by nothing.
- Bad, because the cold frame shares the replay and the shaders with the kept one: a pixel both
  get wrong is found by a golden or an oracle of the engine, not by `recompute`.
- Bad, because a record's text is an interface every layer's kit keeps stable between two runs
  that are compared.
- Neutral, because `recompute` costs a reassemble and two settles where it is called. Run at
  every test's end it takes `flui-cupertino` 1.65 times as long, so it stays a verb.

### Confirmation

- Compile-fail: `recompute` and `frame`, through which alone `capture` is reached, on a
  `Tester` over a generic `Connection`: `flui-testing`'s `scenario_ui` cases
  `recompute_on_a_connection` and `frame_on_a_connection`, beside `settle_on_a_connection`.
- The code a record's producer adds is behind its crate's `testing` feature, which no release
  build of an application turns on: the compiler leaves it out.
- `captures_of_two_mounts_of_one_view_are_equal`,
  `a_frame_reached_by_patches_and_the_frame_painted_whole_capture_alike` and
  `a_capture_survives_its_text` (`flui-testing`).
- `a_planted_change_moves_its_seam_and_its_readers` (`flui-testing`), one row a seam: the set
  of records a planted change moved holds the seam and lies within the seams that read it, and
  every edge of `Seam::reads` is shown by a row that moves its reader.
- `a_planted_stale_result_is_named_at_its_seam` (`flui-testing`), one row a defect of §3's
  table, the layout cache that outlived its input among them:
  a kit's render object or view keeps a result past its input, and `try_recompute` returns
  `Stale` naming that seam and node. The `Scene` row is `a_stale_scene_node_is_named_at_the_scene`:
  no render object keeps a scene node stale, so the scene itself loses what a patch publishes.
  `recompute_of_a_hidden_window_is_refused`. Work a test holds stays held through the verb:
  `held_background_work_stays_held_through_a_recomputation`. The end of a test makes the comparison
  where the run asks for it: `a_stale_result_fails_the_end_of_its_test`.
- `an_image_kept_past_its_scene_is_named_at_the_pixels` (`flui-testing`) is the `Pixels` row, with no
  adapter: a renderer of rectangles that leaves its first image as it was stands behind the seam.
  Beside it `a_window_s_kept_image_is_its_scene_drawn_whole`,
  `a_refused_frame_leaves_no_image_and_the_next_is_drawn_whole`,
  `a_resized_window_is_drawn_at_its_new_size`,
  `a_texture_s_new_image_reaches_the_kept_image_and_the_one_drawn_whole` and
  `a_renderer_that_panicked_is_replaced_and_given_the_textures_again`.
- In `flui-engine`, `a_window_s_renderer_draws_what_a_cold_one_draws` holds `Present::kept` over a run
  of frames to a cold frame and to the capture a golden is drawn by,
  `a_stale_kept_image_parts_from_the_cold_frame` that a damage which misses a change is seen,
  `present_counts_what_the_capture_counted` the counts of each frame, and
  `a_cold_draw_leaves_the_window_s_renderer_alone` a cold draw beside a window's renderer. In the
  facade's `golden` target `a_window_drawn_by_the_engine_keeps_its_scene_drawn_whole` runs a tester's
  window through it. `a_raster_record_survives_what_was_drawn_before` holds the record of one scene to the
  same text after other scenes filled the glyph atlas and the image and path caches, and
  `a_raster_record_parts_at_the_draw_that_differs` one changed colour to one line, and
  `a_raster_record_says_what_each_scissor_cuts` a clip to the draws it cuts,
  `a_raster_record_tells_what_each_draw_reads` a texture, an image and a program to the draw that
  reads it, and in `flui-rendering` `a_3d_command_says_what_its_scene_holds` a 3D scene to its `Scene`
  record. In `flui-testing`
  `what_the_renderer_recorded_is_told_from_what_it_drew` is the row of `Raster` and of `Pixels` in the
  table of planted changes, by a renderer with no adapter.
- `a_report_s_raster_section_covers_the_frames_of_its_move` and
  `a_chunk_recorded_twice_moves_only_the_raster_keys` (`flui-testing`) hold the raster section of a
  window with a renderer, and the scenarios `window_first_frame`, `window_recolored_chunk`,
  `window_panel_under_chunks` and `window_scrolled_one_screen` of `flui-engine`'s `perf` target the
  raster keys of a scene of 1 000 chunks.
- `a_frame_s_damage_is_composed_in_one_place` (`flui-layer`): a patch, a texture's users, both, and
  the threshold over both.
- `a_report_carries_only_the_raster_counters_of_the_frame_its_pump_settled` (`flui-testing`):
  a pump that settled no frame carries no raster counters, not the previous frame's. In
  `flui-engine`, `a_failed_frames_pipeline_builds_reach_the_next_report_of_another_slot`,
  `a_lent_scenes_pipeline_builds_reach_the_next_report`,
  `consecutive_reports_count_each_build_and_eviction_once`,
  `a_torn_painters_evictions_reach_the_next_report` and
  `a_rebuilt_devices_first_report_counts_none_of_the_lost_devices_work`: which report carries the
  painter's work, and `a_report_carries_the_builds_of_every_formats_pipeline_set`;
  `a_window_frame_reports_only_when_its_counters_are_delivered`,
  `a_frame_not_shown_after_its_first_pass_leaves_its_work_to_the_next_report` and
  `a_skipped_frame_leaves_the_painters_work_to_the_next_report`: a report is made only for a
  frame whose counters are delivered and of which a pass committed;
  `a_frame_presented_twice_reports_both_passes`: a frame's counts sum its passes.
- `a_hold_names_the_section_of_each_moved_key` (`flui-testing`).
- `two_tests_and_two_testers_write_apart` (`flui-testing`): captures written under one root by
  two tests, one of them with two testers, are read back whole;
  `a_second_run_leaves_nothing_of_the_first`, a run that holds fewer seams after one that held
  more; and `a_directory_with_an_unlisted_seam_is_refused`.
- `every_raising_verb_leaves_a_capture` (`flui-testing`), one row a panicking verb, `checks`
  and `recompute` among them; `a_parted_recomputation_writes_both_captures`, its refused second
  capture included; `a_failure_writes_the_frame_as_it_stands`, `a_try_form_writes_no_capture`,
  `a_refused_emptying_refuses_every_tester_of_the_test` and
  `a_connection_without_a_frame_says_so`.
- `PipelineOwner::reassemble` clears each node's layout cache and lifts its layout poison:
  `a_reassemble_forgets_a_memoized_intrinsic` and
  `a_reassemble_lifts_poison_and_layout_recovers` (`flui-rendering`).
- §5's host table adds no code and no test: the instruments it orders are held by ADR-0215's
  own (`crates/flui-native/tests/native_recording/mod.rs`, the replay rows of `flui-testing`'s `recording`).
- `every_returning_verb_leaves_a_capture` (`flui-testing`): with `FLUI_TEST_CAPTURE_EVERY` set,
  each verb that returns leaves its step's capture.
- `check_predictions` refuses each wrong prediction alone and computes every answer again,
  caching none: `each_wrong_prediction_is_refused_alone`,
  `a_parent_is_held_to_the_baseline_it_forwards` and
  `a_prediction_check_leaves_the_layout_caches_alone` (`flui-rendering`); the catalog holds
  every row's boxes to it, `every_box_predicts_its_own_layout` and
  `every_box_predicts_its_own_layout_under_any_constraints` (`flui-objects`).
- `measure_counts_no_capture` (`flui-testing`): a window that `Tester::measure` counts, with
  `FLUI_TEST_CAPTURE_EVERY` set, costs what it costs with the variable unset, and only its last
  step leaves a capture.

## Pros and cons of the options

### 1. Keep each layer's own tests, and find the layer by reading

- Good, because nothing is built.
- Bad, because the layer is found by whoever reads fastest, each time anew, and a stale result is
  found only by the widget that happens to show it.

### 2. Flutter's form: text dumps on demand and global debug switches

- Good, because it is known, and `debugDumpApp` prints configuration, which decides whether a
  widget or a render object is at fault.
- Bad, because a mutable global is state of the process, and two windows in one process could not
  differ.
- Bad, because a dump read by a person is not compared by a program: it carries hashes.

### 3. The `tracing` event stream as the record

- Good, because the phases already open spans, and devtools read them.
- Bad, because a subscriber is user code on the frame path; a test that compares streams holds
  every layer to the wording of its events.
- Bad, because an event says that work happened, not what the seam's value is.

### 4. A record at every seam, compared by a program

- Good, because it serves every comparison of two runs, and the capture of one run is the input
  of the test §6 asks for.
- Good, because the records of the scene, the semantics and the render snapshot exist.
- Bad, because alone it names nothing in a single run.

### 5. Hold a tree to its recomputation by a reassemble

- Good, because it needs no expected value and no second run, and it reuses one product path.
- Good, because it tests the reassemble a hot reload depends on with every tree a test mounts.
- Bad, because it is whole-window: it runs where a test calls it, not at every use of a retained
  value.
- Bad, because it cannot find a formula that is wrong on both paths.
- Bad, because it changes the tree it checks: after it the window holds a frame computed whole,
  and it sees only what the reassemble discards.

### 6. Hold each retained value to its recomputation in place

- Good, because the node is named at the moment the stale value is used, mid-test included.
- Bad, because every cache of every layer gains a second, uncached path and a comparison, which is
  production code in the pipeline crates and a cost in every debug frame.
- Neutral, because §4's kit contract is this option for one cache, the intrinsics, where the
  uncached path already exists.

### 7. A second, reference implementation of each layer

- Good, because it catches a defect the recomputation shares with the incremental path.
- Bad, because it is a second framework to keep correct; ADR-0400 §9 already refuses a software
  renderer for the pixels.
- Neutral, because where an independent source exists it is used as data: Parley for text, the
  named adapter for pixels, Flutter's numbers for layout geometry (the spec's corpus).

## More information

The spec `docs/plans/specs/layer-verification/` orders the build and holds the experiments: the
cost of a capture, the cost and the false refusals of `recompute` at a tester's end, the cost of a
window that draws every publication, which of the engine's costs repeat on the software adapter,
the corpus of Flutter's layout numbers, and the golden corpus of the engine's own primitives over
ADR-0400 §6's holder.
