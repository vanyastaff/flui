# ADR-0406: A failure names its layer: every seam of a frame has a record, and a retained result is held to its recomputation

- **Status:** Accepted (2026-11-30)
- **Date:** 2026-11-30
- **Related:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (the tester, `Frame`, `Settled` and the end-of-test checks this record adds to; nothing of it
  is superseded); [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (the cost a scenario holds, which §5 attributes; its files keep their keys);
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §11 (the
  full diff as the oracle of the incremental one, which §3 states for every retained result);
  [ADR-0243](ADR-0243-one-testing-kit-per-layer.md) (one kit per layer: each record and each
  recomputation is its layer's kit's); [ADR-0215](ADR-0215-input-recording-and-backend-conformance.md)
  (the input record); [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  and [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  (where §6's rule is held)
- **Sources:** `flutter/flutter@3.50.1` (commit `ae9b586f`) `packages/flutter`,
  `packages/flutter_test`, `engine/src/flutter/display_list/testing`,
  `engine/src/flutter/impeller/golden_tests`; cited inline

## Context and problem statement

A frame crosses seven seams: a host's input rows, the element tree, the render tree's geometry,
the draw commands, the scene, the raster work and the pixels, with semantics beside them. A test
of a widget fails at the top of that chain, and its cause is as often below it. At `af8d59a`:

| Fact | Evidence |
|------|----------|
| The tester reads four of the seams, each alone | `Frame::report`, `geometry`, `draw_list`, `layers` (`crates/flui-testing/src/frame.rs`) |
| A failed step reports the window's outline and its journal, and nothing below the element tree | `Diagnosis` (`crates/flui-testing/src/scenario/error.rs:256`) |
| What the raster side did is private to the engine's own tests | `pub(crate) struct RasterCounters` (`crates/flui-engine/src/frame/protocol.rs:27`) |
| One retained result has an oracle, the damage of a scene patch | ADR-0304 §11, `LayerDiffer` |
| A scenario's heap and instruction counts are one sum for all layers | `crates/flui-widgets/perf/baseline/*.toml`: `allocations`, `instructions` |

The defects reviews find most often here are a copy of state that misses its source and a mark
that was not made ([`AGENTS.md`](../../AGENTS.md), "Recurring defects"). Both are invisible at the
layer that holds them and show as a wrong widget several layers up. The retained scene (ADR-0304)
adds retained results to every layer below paint.

Which instrument tells, from a failed test or a moved cost, which layer is at fault, and what
keeps the fault from returning?

## Decision drivers

- The reader of a failure is usually an agent: an attribution a program computes is used, one
  that needs a person to read three dumps is not.
- A retained result is correct only if it equals its recomputation; no test of a widget states
  that, and no layer but the scene's states it for itself.
- No process-global state ([`AGENTS.md`](../../AGENTS.md), "Rules a reader holds"), and the frame
  path stays synchronous.
- A release binary pays nothing for a diagnostic (ADR-0402, the `size` job).
- One kit per layer; the tester composes the kits and owns no layer's knowledge.
- Time is not a gate (ADR-0396); a cost is a count.

## Considered options

1. Keep each layer's own tests, and find the layer of a failure by reading.
2. Flutter's form: text dumps on demand and global debug switches.
3. The `tracing` event stream as the record: every layer emits events, a test compares streams.
4. A record at every seam, read by the tester; every retained result held to its recomputation;
   a moved cost attributed to the crate that spent it.
5. A second, reference implementation of each layer as its oracle.

## Decision

Chosen option: 4. A seam's record is a value the layer's kit produces, so comparing two frames is
a computation; a recomputation is the one oracle that needs no expected value written by hand.

### §1. A seam has one record, produced by the kit of the layer that writes the seam

```rust
// flui_testing::frame
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Seam { Input, Build, Layout, Paint, Semantics, Scene, Raster, Pixels }

impl Seam {
    /// The seams this one is computed from.
    pub fn reads(self) -> &'static [Seam];
    /// The crate that computes it.
    pub fn producer(self) -> &'static str;
}
```

| Seam | Record | Its kit | Reads |
|------|--------|---------|-------|
| `Input` | the `HostInput` rows the window applied (ADR-0215) | `flui_testing::recording` | nothing |
| `Build` | the element tree: each element's view type and depth | `flui_view::testing` | `Input` |
| `Layout` | each render object's type, depth, constraints, size and offset | `flui_rendering::testing` | `Build` |
| `Paint` | the draw commands in paint order (`DrawList`) | `flui_testing::frame` over `flui_layer` | `Layout` |
| `Semantics` | the semantics outline (`flui_protocol::tree::outline`) | `flui_protocol` | `Layout` |
| `Scene` | the layers by depth (`LayerOutline`) and the frame's damage | `flui_rendering::testing`, `flui_layer::testing` | `Paint` |
| `Raster` | the passes and what each recorded or replayed | `flui_engine::testing` | `Scene` |
| `Pixels` | the frame the golden seam of ADR-0400 §6 rasterizes | `flui_testing::golden` | `Raster` |

A record is an owned value that is `PartialEq` and prints as text, one node or command a line. It
holds no address, no id a process mints and no count of work: a node is named by its place in the
walk, so two mounts of one view in two processes print the same record. The `Layout` record holds
each node's constraints beside its size, so an input that changed is told apart from an output
that changed.

Counterparts in Flutter 3.50.1: `debugDumpApp` (`widgets/binding.dart:1986`),
`debugDumpRenderTree` and `debugDumpLayerTree` (`rendering/binding.dart:758`, `:775`),
`debugDumpSemanticsTree` (`:815`). Flutter prints each for a person and holds none as a value; FLUI
compares them, which a dump with object hashes in it does not allow.

### §2. A capture is the records of one frame, and two captures name the seam where they part

```rust
impl<S> Frame<'_, S> where Headless<S>: Target {
    /// The record of every seam this frame can read.
    pub fn capture(&mut self) -> FrameCapture;
}

impl FrameCapture {
    pub fn record(&self, seam: Seam) -> Option<&str>;
    /// The seams whose records differ while every seam they read is equal in both.
    pub fn divergence(&self, other: &FrameCapture) -> Vec<Divergence>;
    pub fn write(&self, directory: &Path) -> io::Result<()>;
    pub fn try_read(directory: &Path) -> Result<Self, CaptureError>;
}

#[non_exhaustive]
pub struct Divergence { pub seam: Seam, pub line: usize, pub ours: String, pub theirs: String }
```

A capture exists where a `Frame` does, on `Tester<Headless<_>>`, and holds the seams that depth
reads: `Semantics` only where the window is observed, `Raster` and `Pixels` only where the test
has the renderer of ADR-0400 §6. A seam a capture does not hold is absent from a comparison, and
the comparison says so.

`divergence` blames a seam when its record differs and the records of the seams it reads do not.
The defect is then in that seam's producer, or in a part of the seam above that its record does
not print: the line of the divergence names the node, which bounds the search to that node's code
in the producer and the element that configures it.

A capture is written as one text file a seam in a directory, so `diff -r` and `git diff` read two
of them. The tester's one report (ADR-0400 §7) writes the capture of the frame a test failed on
when the variable `FLUI_TEST_CAPTURE` names a directory, and its diagnosis names the path; with
the variable unset a test writes no file. `flui test` sets it; `flui test --capture` also writes
the capture of each test that passed, which is what a run at another commit, on another adapter
or with another feature set is compared with.

Counterpart: `showAppDumpInErrors` (`flutter_test/lib/src/binding.dart:1681`), which adds
`debugDumpApp` to a failure's text. FLUI writes every seam, to files, because the cause is rarely
in the tree the test looked at.

### §3. A retained result equals its recomputation, and the ladder names the layer where it does not

Each layer that keeps a result from one frame to the next gives, in its kit, one function that
discards what it kept for a whole window, so that its next frame computes the result from the
layer's input:

| Rung | Discards | Its kit |
|------|----------|---------|
| `Raster` | the recordings the painter kept | `flui_engine::testing` |
| `Scene` | the retained scene: every boundary is published again | `flui_layer::testing` |
| `Paint` | every node's paint | `flui_rendering::testing` |
| `Layout` | every node's layout, its cached intrinsics included | `flui_rendering::testing` |
| `Build` | every element's build | `flui_view::testing` |

```rust
impl<S> Settled<'_, Headless<S>> where Headless<S>: Target {
    /// Climbs the ladder from `Raster` to `Build`; panics at the first rung whose frame's
    /// capture differs from the settled frame's.
    #[track_caller]
    pub fn recompute(&mut self);
    pub fn try_recompute(&mut self) -> Result<(), TestError>; // TestError::Stale { rung, divergence }
}
```

The ladder climbs from the bottom. A rung discards its layer's result, runs one frame with the
clock where `Settled` froze it, and compares that frame's capture with the settled frame's. Every
rung below has already shown its layer equal to its recomputation, so the first rung whose
capture differs names the layer that held a stale result, and the divergence names the node. A
rung whose layer the test's depth cannot read (no renderer: `Raster`) is skipped and named as
skipped.

The end-of-test checks of ADR-0400 §7 climb the ladder once on the frame they settle, where the
measured cost allows it (the spec's experiment decides the default); a test turns it off with a
reason, as it does any end check.

The hot-reload reassemble (`PipelineOwner::reassemble`, `BuildOwner::reassemble`) discards every
layer's result at once and so cannot name a layer; the rungs are narrower functions over the same
marks, and reassemble stays what a reload calls.

No counterpart in Flutter: its layers keep less, and `debugCheckIntrinsicSizes`
(`rendering/box.dart:2657`) recomputes one cache, the intrinsics. The departure is an addition a
retained scene needs; it changes nothing an application author writes.

### §4. A layer's contract is checked where its output is committed

A contract states what a seam's value must be whatever produced it. `BoxProtocol` already checks a
committed size against its constraints and for finiteness, in every build, as
`RenderError::InvalidGeometry`. Contracts added from here on follow that placement, with the cost
decided by their kind:

- a contract that costs O(1) a node runs under `cfg(debug_assertions)` and reports its layer's
  typed error naming the node;
- a contract that costs more (an intrinsic size against the layout it predicts, as
  `debugCheckIntrinsicSizes` does) runs only where the layer's kit turns it on, behind the
  `testing` feature, and the tester turns it on for every mount.

Neither kind compiles into a release binary. A check that relates two seams (a semantics rectangle
against the geometry it was derived from, the changed pixels against the damage) belongs to no
layer; it is an end check of the tester over a capture, and it joins the default set only after a
run over the whole suite in report-only mode shows no false refusal.

Counterpart: Flutter's `debugAssertDoesMeetConstraints` (`rendering/box.dart:2566`) and its
`debugCheck*` switches (`rendering/debug.dart:117`). Those are mutable globals; here the switch is
a value the kit hands the owner of one window.

### §5. A cost that moved is attributed to the crate that spent it

ADR-0396's files and keys stand. Attribution is a second reading of the same window:

- a work counter belongs to one phase, by the report type that declares it
  (`FrameBuildReport`, `PipelineCounters`, `SceneReport`, and the raster counts once a test with
  a renderer reads them); `Baselines::hold` groups the keys that moved by phase;
- heap: `heap::sites` sums a window's allocations by the FLUI line that asked, and
  `perf::CostCapture` sums those by crate;
- instructions: the callgrind run the `instructions` key is counted in already holds a cost per
  function; `CostCapture` sums it by the crate of the function's path.

A `CostCapture` is text, one crate a line, written beside a frame capture, and two of them are
compared as two frame captures are. It is a report, not a gate: a per-crate number becomes a key
of a baseline file only after its spread over repeated CI runs is measured to be inside the
tolerance ADR-0396 §3 gives the sum.

Counterpart: `debugProfileBuildsEnabled` (`widgets/debug.dart:137`), `debugProfileLayoutsEnabled`
and `debugProfilePaintsEnabled` (`rendering/debug.dart:143`, `:172`) and the UI and raster tracks
of DevTools, which split time by phase. FLUI splits counts, for ADR-0396's reason.

### §6. A fix is pinned in the crate of the line it changed

The regression test of a defect is a test of the crate that owns the fixed line, through that
crate's public API or its kit, and reaches the line with no layer above it mounted. Its input is
the record of the seam above the layer, taken from the capture of the failure. Where the
behaviour an application saw was pinned by no test, a scenario of the widget is added as well, not
instead.

A defect of a kind §3 or §4 can state gets its rung or its contract, so that every test from then
on holds it. This is a rule a reader holds ([`AGENTS.md`](../../AGENTS.md), "Definition of Done"):
the mutation run over the change's own lines already shows that some test fails without the fix,
and the `tests` lens of the review asks whether that test is the fixed crate's own.

### Consequences

- Good, because a failure's first report names a crate and a node, with no second run.
- Good, because a stale cache or a missing mark fails in the test that created it, not in the test
  of whichever widget shows it first.
- Good, because two runs are compared with `diff`: two commits, two adapters, two feature sets,
  incremental and recomputed.
- Bad, because a record is a projection. A defect in something no record prints is blamed one seam
  late, on the node where it first shows.
- Bad, because the ladder runs five frames at the end of a test. Where that is too slow for a
  suite, the suite climbs it on failure and on `main` only.
- Bad, because a record's text is an interface every layer's kit must keep stable across runs:
  a new field of a record moves every capture a comparison was stored for.
- Neutral, because the records of `Paint`, `Scene` and `Semantics` exist; this record names
  them and adds `Build`, `Layout`, `Raster` and the capture over them.

### Confirmation

- Compile-fail: `capture` and `recompute` on a `Tester` over a generic `Connection`, in
  `flui-testing`'s trybuild cases beside `settle_on_a_connection`.
- `captures_of_two_mounts_of_one_view_are_equal` and `a_capture_survives_its_text`
  (`flui-testing`): a record holds no identity, and `write` then `try_read` returns the capture.
- `a_planted_stale_result_is_named_at_its_rung` (`flui-testing`), a table with one row a rung: a
  layer's kit plants a result that misses its source, and the ladder names that rung and node.
  A row is added with each rung.
- `a_divergence_names_the_first_seam_that_differs` (`flui-testing`), a table over pairs of
  captures that differ at one seam and below it.
- The `size` job and the perf gate unchanged by each change that adds a contract or a rung: a
  release binary and a held scenario cost what they did.
- The spec `docs/plans/specs/layer-verification/` holds the experiments that decide the defaults
  (the ladder in every test, the cross-seam checks) and records each number here when it is
  taken.

## Pros and cons of the options

### 1. Keep each layer's own tests, and find the layer by reading

- Good, because nothing is built.
- Bad, because the layer is found by whoever reads fastest, each time anew, and a stale result is
  found only by the widget that happens to show it.

### 2. Flutter's form: text dumps on demand and global debug switches

- Good, because it is known, and the dumps exist in part.
- Bad, because a mutable global is state of the process, which the repository refuses, and two
  windows in one process could not differ.
- Bad, because a dump read by a person is not compared by a program: it carries hashes and
  addresses.

### 3. The `tracing` event stream as the record

- Good, because the phases already open spans, and devtools read them.
- Bad, because a subscriber is user code on the frame path and process-global by default; a test
  that compares streams holds every layer to the wording of its events.
- Bad, because an event says that work happened, not what the seam's value is.

### 4. A record at every seam, the recomputation as oracle, a cost attributed by crate

- Good, because every part is a value a kit produces, behind `testing`.
- Good, because the oracle needs no expected value.
- Bad, because five kits gain a function each, and their text is an interface.

### 5. A second, reference implementation of each layer

- Good, because it catches a defect the recomputation shares with the incremental path.
- Bad, because it is a second framework to keep correct; ADR-0400 §9 already refuses a software
  renderer for the pixels.
- Neutral, because where an independent source exists it is used as data: Parley for text, the
  named adapter for pixels, Flutter's numbers for layout geometry (the spec's corpus).

## More information

The spec `docs/plans/specs/layer-verification/` orders the build and holds the experiments. The
golden corpus of the engine's own primitives, by the pattern of `CanvasCompareTester`
(`flutter/flutter@3.50.1 engine/src/flutter/display_list/testing/dl_rendering_unittests.cc:910`)
and `impeller/golden_tests`, is a task of that spec over ADR-0400 §6's holder and needs no decision
of its own.
