# ADR-0406: A failure names its layer: every seam of a frame has a record, and a retained result is held to its recomputation

- **Status:** Accepted (2026-11-30)
- **Date:** 2026-11-30
- **Related:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (the tester and `Frame` this record adds reads and one verb to; its `Settled`, its end checks
  and their order stand as they are);
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) (the
  retained scene, whose content §3 compares; its §11 holds damage by containment and is a
  different check); [ADR-0393](ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)
  §1 (the reassemble §3 runs); [ADR-0243](ADR-0243-one-testing-kit-per-layer.md) (one kit per
  layer: each record is its layer's kit's);
  [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (cost, which this record leaves alone);
  [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  (where §5's rule is held)
- **Sources:** `flutter/flutter@3.50.1` (commit `ae9b586f`) `packages/flutter`,
  `packages/flutter_test`; cited inline

## Context and problem statement

A frame is computed in steps: the element tree, each render object's configuration, layout,
paint, semantics, the retained scene, pixels. A test of a widget fails at the top of that chain,
and its cause is as often below it. At `af8d59a`:

| Fact | Evidence |
|------|----------|
| The tester reads four of those values, each alone | `Frame::report`, `geometry`, `draw_list`, `layers` (`crates/flui-testing/src/frame.rs`) |
| Its draw list and its layers are both read from the presented scene, so nothing reads what paint produced apart from what the scene retained | `Frame::draw_list` and `Frame::layers` over `host.sink()` (`frame.rs:126-147`) |
| A failed step reports the window's outline and its journal, and nothing below the element tree | `Diagnosis` (`crates/flui-testing/src/scenario/error.rs:256`) |
| No test of a tree holds a retained result to its recomputation | ADR-0304 §11 holds a scene patch's damage, by containment, in `flui-layer`'s own tests |
| The recomputation exists: a reassemble renews the scene, rebuilds every element and makes all four pipeline marks | `PipelineOwner::reassemble` (`crates/flui-rendering/src/pipeline/owner/reassemble.rs:27`), `PresentationState::reassemble` (`crates/flui-runtime/src/presentation.rs:1110`) |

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
- The pipeline crates take only render-scaling's tasks and defect fixes for now
  ([`AGENTS.md`](../../AGENTS.md), "Working here"): what this record adds to them is test support.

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
| A stale retained result or a mark not made | §3, in the failing run |
| An output no input allows (a size outside its constraints) | §4, in the failing run |
| A value that changed between two runs: two commits, two feature sets, two platforms | §2, which needs the second run |
| A value that was never right, in a new test | nothing computes it: the capture is read against the test's expectation, top down |

### §1. A seam has one record, produced by the kit of the layer that computes it

```rust
// flui_testing::frame
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Seam { Build, Configuration, Layout, Paint, Semantics, Scene, Pixels }

impl Seam {
    /// The seams this one is computed from.
    pub fn reads(self) -> &'static [Seam];
}
```

| Seam | Record: one line a node | Computed by | Read from | Reads |
|------|-------------------------|-------------|-----------|-------|
| `Build` | each element's view type and depth | `flui-view`, from the views an application wrote | the element tree, `flui_view::testing` | nothing |
| `Configuration` | each render object's type, depth and own fields | the element that owns it | the pipeline's snapshot, `flui_rendering::testing::inspect::render_snapshot` | `Build` |
| `Layout` | each render object's constraints, size and offset | the render object's layout | the same snapshot | `Configuration` |
| `Paint` | each repaint boundary's commands, in the boundary's own coordinates | the render objects' paint | the content the pipeline keeps for each boundary it published, `flui_rendering::testing` | `Configuration`, `Layout` |
| `Semantics` | the semantics outline | the semantics phase | `flui_protocol::tree::outline` | `Configuration`, `Layout` |
| `Scene` | the presented scene: its layers by depth and its commands placed in the window | `flui-layer`, driven by the presentation in `flui-runtime` | the window's sink: `LayerOutline`, `DrawList` | `Paint`, `Layout` |
| `Pixels` | the frame ADR-0400 §6's seam rasterizes | `flui-engine` on the named adapter | `flui_testing::golden` | `Scene` |

A record states what a frame is, never how it was reached: it holds no address, no id a process
mints, no count of work, no damage and nothing of the frame before it. A node is named by its
place in the walk, so two mounts of one view in two processes print the same record, and so do a
frame reached by patches and the same frame painted whole. A fact about the path to a frame (what
was laid out, patched, recorded or replayed) is a count of `Frame::report`, where ADR-0396 holds
it.

`Configuration` is a seam of its own because it is where a widget's mistake lands: a view that
builds the wrong padding leaves `Build` equal and `Configuration` different, and is told apart
from a layout that computes the wrong size from the right padding.

The input a window applied is not a seam. It is a history, not a value of a frame, and ADR-0215's
recording already holds it for replay.

Counterparts in Flutter 3.50.1: `debugDumpApp` (`widgets/binding.dart:1986`), which prints each
widget with its properties; `debugDumpRenderTree` and `debugDumpLayerTree`
(`rendering/binding.dart:758`, `:775`); `debugDumpSemanticsTree` (`:815`). Flutter prints each for
a person and holds none as a value; FLUI compares them, which a dump with object hashes in it does
not allow.

### §2. A capture is the records of one frame, and two captures name the seam where they part

```rust
impl<S> Frame<'_, S> where Headless<S>: Target {
    /// The record of every seam this frame can read. It reads the frame as presented: no owner
    /// turn runs first.
    pub fn capture(&self) -> FrameCapture;
}

impl FrameCapture {
    /// What the frame was taken on: the window's logical size and scale, its platform
    /// convention, whether it was settled, and the adapter where `Pixels` is held.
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
reads: `Semantics` only where the window is observed, `Pixels` only where the test has the
renderer of ADR-0400 §6.

`divergence` blames a seam when its record differs and the records of the seams it reads do not.
`Seam::reads` is the table above, and one test holds it to the code: for each seam, a change
planted in the layer that computes it moves that seam's record and no record of a seam it reads
(`a_planted_change_moves_its_own_seam_first`).

**Where a capture is written.** Off `wasm32`, `FrameCapture::write(&self, directory)` writes one
text file a seam and the header, and `FrameCapture::try_read` reads them back. With the variable
`FLUI_TEST_CAPTURE` naming a root, the tester writes the capture of the last presented frame to
`<root>/<test>/<tester>/<label>/`, where `<test>` is the running test's name with its path
separators replaced, `<tester>` counts the testers that test mounted, from 1, and `<label>` is
`failed` or `end`:

- the panicking form of a verb writes `failed` before it raises, so the thread is not unwinding
  and the frame is the one the verb refused; a `try_` error writes nothing, since the test may
  expect it, and the test can ask `t.frame().capture()` itself;
- `finish` writes `end` when `FLUI_TEST_CAPTURE_EVERY` is set as well: the capture of a test that
  passed, which is what a run at another commit is compared with;
- a frame that panicked is not captured: the panic unwinds out of the pump with no frame
  presented, and what a tester's `Drop` could read then is half the failed frame and half the
  one before it.

A tester that cannot name its test writes nothing and says so in its diagnosis. With the variable
unset no file is written. `flui test` sets it, and `flui test --capture` sets both.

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
the root, rebuilds every element with its state kept, and marks layout, compositing bits, paint
and semantics on every render object. It is one existing path, so no layer gains a second way to
discard what it kept, and a retained result the reassemble forgets to discard is a defect of hot
reload as much as of this check.

A tree with no stale result presents, after it, a frame whose every record equals the settled
frame's. Where one does not, §2's rule names the layer:

| What differs, with the seams it reads equal | The defect |
|---------------------------------------------|------------|
| `Build` | a `build` that is not a function of its inputs |
| `Configuration` | an element that did not rebuild when what it reads changed, or did not hand its render object the new value |
| `Layout` | a layout mark not made, or a layout cache that outlived its input |
| `Paint` | a paint or compositing-bits mark not made |
| `Semantics` | a semantics mark not made |
| `Scene` | a scene node the patch left stale |
| `Pixels` | a recording the painter replayed after its content changed |

`recompute` is a verb of the tester, not of `Settled`: it presents frames, so it ends any
`Settled` the test held, and a test that goes on after a `Stale` it handled reads the recomputed
frame and says so by calling `settle` again. A window that presents no frame for the reassemble
(it is hidden) is refused with `TestError::NotRecomputed`, not passed. The verb can be called at
any step of a test, which is how a result that is stale between two steps and repaired by a third
is caught.

Whether a tester's end calls it for every test is not decided here. ADR-0400 §7 fixes the end's
checks and their order; adding one is a change to that section, made when the spec's experiments
have its cost and its false refusals.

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
- More than that (an intrinsic size against the layout it predicts): it is a function of the
  layer's kit that a test of a render object calls, behind `testing`. Its queries bypass the
  layout caches, so that turning the check on changes neither which marks escalate nor what a
  scenario counts. Flutter's `debugCheckIntrinsicSizes` does the same:
  `shouldCache = !RenderObject.debugCheckingIntrinsics` (`rendering/box.dart:1600`).

A kit function is not on for every mount: the catalog of render objects
(`render_object_harness`) and the tables of a render object's own tests call it.

### §5. A fix is pinned in the crate of the line it changed

The regression test of a defect is a test of the crate that owns the fixed line, through that
crate's public API or its kit, and reaches the line with no layer above it mounted. Its input is
the record of the seams the layer reads, taken from the capture of the failure. Where the
behaviour an application saw was pinned by no test, a scenario of the widget is added as well, not
instead.

[`AGENTS.md`](../../AGENTS.md), "Definition of Done", states the rule, and the readers of "Before a
merge" hold it (ADR-0371): the mutation run over the change's own lines shows that some test fails
without the fix, and a reader checks that the test is the fixed crate's own.

### Consequences

- Good, because a stale result or a mark not made is named, with its node, in the run that
  failed.
- Good, because two runs are compared by `diff`: two commits, two adapters, two feature sets.
- Good, because a widget's wrong configuration and a render object's wrong layout land on
  different seams.
- Bad, because a value that was never right is named by nothing: the capture shortens the read,
  it does not replace it.
- Bad, because a record is a projection. A defect in state no record prints is blamed on the
  first seam where it shows, and one that shows in none is not found.
- Bad, because the recomputation shares every formula with the incremental path: it finds what
  was not recomputed, never what is computed wrongly.
- Bad, because a record's text is an interface every layer's kit keeps stable between two runs
  that are compared.
- Neutral, because `recompute` costs a reassemble and two settles where it is called; whether
  every test pays that at its end is the spec's experiment.

### Confirmation

- Compile-fail: `capture` and `recompute` on a `Tester` over a generic `Connection`, in
  `flui-testing`'s `scenario_ui` cases beside `settle_on_a_connection`.
- The code a record's producer adds is behind its crate's `testing` feature, which no release
  build of an application turns on: the compiler leaves it out.
- `captures_of_two_mounts_of_one_view_are_equal`,
  `a_frame_reached_by_patches_and_the_frame_painted_whole_capture_alike` and
  `a_capture_survives_its_text` (`flui-testing`).
- `a_planted_change_moves_its_own_seam_first` (`flui-testing`), one row a seam, which holds
  `Seam::reads` to where each record is computed.
- `a_planted_stale_result_is_named_at_its_seam` (`flui-testing`), one row a line of §3's table:
  a kit's render object or view keeps a result past its input, and `try_recompute` returns
  `Stale` naming that seam and node. `recompute_of_a_hidden_window_is_refused`.
- `two_tests_and_two_testers_write_apart` (`flui-testing`): captures written under one root by
  two tests, one of them with two testers, are read back whole.
- `measure_counts_no_capture` (`flui-testing`): a window that `Tester::measure` counts, with
  `FLUI_TEST_CAPTURE` set, costs what it costs with the variable unset.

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
  of the test §5 asks for.
- Good, because the records of the scene, the semantics and the render snapshot exist.
- Bad, because alone it names nothing in a single run.

### 5. Hold a tree to its recomputation by a reassemble

- Good, because it needs no expected value and no second run, and it reuses one product path.
- Good, because it tests the reassemble a hot reload depends on with every tree a test mounts.
- Bad, because it is whole-window: it runs where a test calls it, not at every use of a retained
  value.
- Bad, because it cannot find a formula that is wrong on both paths.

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
cost of a capture, the cost and the false refusals of `recompute` at a tester's end, the corpus of
Flutter's layout numbers, and the golden corpus of the engine's own primitives over ADR-0400 §6's
holder.
