# flui-driver: tasks

- **Status:** approved by the owner (2026-10-20). The table below gives each task's state; the
  cards after it are the tasks still open.
- **Date:** 2026-10-17
- **Design:** [design.md](design.md); requirements: [requirements.md](requirements.md); ADRs:
  [ADR-0238](../../../adr/ADR-0238-flui-driver-protocol.md),
  [ADR-0239](../../../adr/ADR-0239-every-debug-app-hosts-the-driver-agent.md),
  [ADR-0240](../../../adr/ADR-0240-semantics-identifier.md),
  [ADR-0241](../../../adr/ADR-0241-driver-trace-format.md),
  [ADR-0242](../../../adr/ADR-0242-typed-inspect-and-tracing-conventions.md),
  [ADR-0400](../../../adr/ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (the Rust front end and the `headless` feature are replaced; the plan is
  [testing-platform](../testing-platform/tasks.md))
- **Base:** `main` @ `0afed8f`.
- **Names:** the methods, tiers and tools here are spelled as
  [ADR-0403](../../../adr/ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)
  decides them. The reads of its §6 are not built
  (`docs/gaps.md`).

## Status

| Task | What | Status | Evidence |
|---|---|---|---|
| FD1 | Protocol: method table, tiers, wire types, error codes, schema golden | done | #1782; `crates/flui-protocol/tests/method_table.rs` |
| FD2 | Semantics identifier (ADR-0240) | done | #1809, #1814; `crates/flui-semantics/tests/identifier.rs` |
| FD3 | Locator resolution and actionability facts in `flui-semantics::agent` | done | #1890; `crates/flui-semantics/src/agent/locate.rs`, `actionability.rs` |
| FD4 | Inspection of the element, render and layer trees | done | #1796; `crates/flui-view/tests/inspect_reentry.rs` |
| FD5 | Runtime agent: owner jobs, snapshot delta, waits, events | done | #1968, #1980, #1995, #2139, #2148, #2153; `crates/flui-runtime/src/ui_runtime/agent_serve.rs` |
| FD6 | Synthetic input, input journal, recording taps | done | #2291, #2294, #2295, #2298, #2301, #2305, #2307, #2311, #2313 |
| FD7 | Agent server in `flui-app` | done | `crates/flui-app/src/app/agent/served/`, `served/tests.rs` |
| FD8 | Presented-frame capture | done | `a_conversation_sends_the_pixels_its_answer_announces` (`crates/flui-runtime/tests/contracts/agent_screenshot.rs`), `the_apps_capture_is_the_rows_behind_its_answer` (`crates/flui-driver/tests/pixels.rs`), `a_payload_reaches_the_client_as_the_frame_it_is` (the browser relay) |
| FD9 | `flui-driver` core | done | #2902; `crates/flui-driver/tests/main.rs`, `failure_matrix.rs`; the `Driver`/`Window`/`expect` surface was replaced by `Device` under `flui_testing::Tester`, moved to testing-platform TP18 |
| FD10 | Pixels and trace | done | #2948; `crates/flui-driver/tests/pixels.rs`, `trace.rs` |
| FD11 | Windows lane | done | `crates/flui-driver/tests/windows_lane.rs`; device runs: `docs/gaps.md` |
| FD12 | Chrome lane | done | `crates/flui-driver/tests/chrome_lane.rs`; device runs: `docs/gaps.md` |
| FD13 | Android lane | done | `crates/flui-driver/tests/android_lane.rs`; device runs: `docs/gaps.md` |
| FD14 | macOS lane | done | #2927; `crates/flui-driver/tests/macos_lane.rs`; device runs: `docs/gaps.md` |
| FD15 | iOS Simulator lane | partly | `crates/flui-driver/tests/ios_simulator_lane.rs`, and the tree read against DeviceHub's recorded windows (`ios_simulator_recorded`, Xcode 27.1); `ios_simulator::the_ios_roles_scenario_runs_through_the_simulators_window` and `ios_simulator::the_ios_accessibility_scenario_runs_through_the_simulators_window` passed on DeviceHub (2026-12-23); sends no input (no go on the HID spike), and Simulator.app's runs and recordings are owed: `docs/gaps.md` |
| FD16 | Linux lanes (X11, Wayland) | done | `crates/flui-driver/tests/x11_lane.rs`, `wayland_lane.rs`; device runs: `docs/gaps.md` |
| FD17 | `flui drive` CLI and `flui mcp` adapter | in progress | ADR-0421 §1–§2 (window leases) and §5 (run identity) built, the handles of the front ends as ADR-0502 has them; `flui drive <group> <member>` and `flui drive call` built (`crates/flui-cli/src/commands/drive/`), `flui drive session` (`src/agent/drive_session.rs`) without `launch`, and `flui drive trace codegen` and `replay` (`src/commands/drive/trace.rs`) without `pack`; `flui mcp` serves the adapter (`crates/flui-driver/src/mcp.rs`, `tests/mcp.rs`), whose missing parts `docs/gaps.md` lists under ADR-0421; R16's `boxes` waits for a node's bounds in the window's points, which are surface pixels now |
| FD18 | Inspector app and `flui inspect` | partly | `tools/flui-inspector/tests/inspecting.rs`, `crates/flui-cli/tests/cli_inspect.rs`; the timeline and the trace player are missing |
| FD19 | Gallery suite, deletions, docs | not started | `tools/desktop-mcp` still exists; the old gallery, probes, device checks and `cargo xtask device` went with #1827 |
| FD20 | Performance: samples, `PerfReport`, budgets, `perf.expect` | partly | protocol types in `crates/flui-protocol/src/perf.rs`; the runtime's part moved to testing-platform TP2; per-target budgets and the driver's `perf.expect` are missing |
| FD21 | Accessibility audit | partly | `crates/flui-runtime/src/ui_runtime/agent_audit.rs`, `crates/flui-semantics/src/audit.rs`; the runtime's part moved to testing-platform TP2; `audit.alternatives` in the driver and the `a11y-audit` scenario are missing |
| FD22 | Exploration | partly | `crates/flui-driver/src/explore.rs`, `tests/explore.rs`: the search, what must hold, shortening, a failure written as a test; `flui drive explore` (`crates/flui-cli/src/commands/drive/explore.rs`); the MCP tool is missing |
| FD23 | Layout facts, assertions and lint | partly | WCAG text contrast in `crates/flui-rendering/src/audit.rs` (testing-platform TP2); layout facts, `layout.expect`, `audit.layout`, `audit.text_scale`, `audit.screen` and the benchmark are missing |
| FD24 | Layout snapshot and annotated capture | not started | no `layout.snapshot` |
| FD25 | Parity coverage and `cargo xtask parity` | not started | no `parity` gate or `--parity` report |
| FD26 | Self-contained: baseline review, reports, devices, `--repeat`, `--offline` | not started | no `report.write` or `baseline.accept` |
| FD27 | `Inspect` core | done | #1773; `crates/flui-foundation/tests/inspect.rs` |
| FD28 | Migration onto `Inspect`; `Diagnosticable` deleted | done | #2163, #2168 |
| FD29 | Tracing conventions and one span stream | done | #2184, #2189 |
| FD30 | Creation sites and tree context on errors | partly | #2229, #2235, #2244; `crates/flui-foundation/src/creation_site.rs`, `tree_error.rs`; `examples/gallery/tests/coverage.rs` (`every_exported_view_says_where_it_was_made`) and `pages.rs`; context in the driver's error details and trace rows is missing |
| FD31 | Phase guard for build and inspection | done | #1804; `crates/flui-view/tests/inspect_reentry.rs`, `crates/flui-rendering/tests/render_inspect_reentry.rs` |

The sections and evidence of the finished tasks are in this file at commit 0afed8f, linked as
https://github.com/vanyastaff/flui/blob/0afed8f2c168909e9a0a9becab176b2778480a87/docs/plans/specs/flui-driver/tasks.md

## Execution rules

- One task is one worktree (`git worktree add`) and one PR, with
  `cargo xtask check-changed` green.
- Each behaviour test fails with its production hunk reverted, run in an isolated checkout.
- Test names carry no task or requirement IDs.
- Each consumer-visible task adds `changelog.d/<branch-slug>.md`. A task that changes what a
  platform supports updates its row in `docs/platform-parity.md` and its entry in `docs/gaps.md`;
  ✅ only after a run on that platform.
- Where it runs: L Linux CI; W Windows on the owner's machine; A Android over `adb`; B Chrome; M macOS;
  S iOS Simulator (macOS); X Xvfb; WL Wayland (WSLg or weston).
- No slicing: everything the design defines is built here; order, not omission.

## Dependency graph

```mermaid
graph LR
  FD1 --> FD3 & FD4
  FD27 --> FD4 & FD28 & FD30
  FD28 --> FD23
  FD29 --> FD20
  FD2 --> FD3
  FD4 --> FD31 --> FD5
  FD3 & FD4 --> FD5 --> FD6 & FD7
  FD7 --> FD8
  FD6 & FD7 --> FD9
  FD8 & FD9 --> FD10
  FD9 --> FD11 & FD12 & FD13 & FD14 & FD15 & FD16
  FD9 & FD10 --> FD17 --> FD18
  FD5 & FD9 --> FD20
  FD3 & FD9 --> FD21
  FD10 --> FD22
  FD4 & FD9 --> FD23 --> FD24
  FD10 --> FD24
  FD9 --> FD25
  FD10 & FD13 & FD15 --> FD26 --> FD18
  FD11 & FD12 & FD13 & FD14 & FD15 & FD16 & FD17 & FD20 & FD21 & FD22 & FD24 & FD25 & FD26 & FD28 & FD30 --> FD19
  IC["interaction/completeness merged"] -.-> FD6 & FD11 & FD12 & FD13 & FD21
  GAL["interaction_gallery + windows-gallery"] -.-> FD11 & FD19
```

## Open cards

### FD17. CLI and MCP

- **Changes:**
  - `flui-cli`: `flui drive <group> <member>` with typed flags and `flui drive call`;
  - the session file plus a `0600` token file;
  - human and `--json` output, exit codes 0, 1 and 2;
  - `flui drive trace replay|codegen|pack`;
  - the OS-input announcement with its grace period and `--yes`;
  - `flui mcp` over the `flui-driver` `mcp` feature, with the core tier listed by
    default and `--caps control,input,inspect,pixels,record,perf,audit,explore,layout,vision`,
    each tool named for its method (ADR-0403 §7), `isError` errors, snapshot deltas after acts
    and image content for screenshots;
  - the output directory of recordings, `--allow` and `--keep-text` on `flui mcp`.
- **Done when:**
  - the record "Open design" below asks for is accepted, and this card states what it decided;
  - coverage tests show every method has a typed subcommand and is reachable as an MCP tool under
    some tier;
  - `tools/list` without `--caps` lists only the core set;
  - an MCP stdio round trip (the client moved from desktop-mcp's `tests/support`) launches a
    headless-capable example, locates, taps and asserts;
  - CLI calls across invocations reuse handles.
- **Open design.** ADR-0403 names the methods and does not say how a front end whose connection
  can end before its caller's next call serves them. That is one decision record, written
  before this card's adapter and its `flui drive` are built, and read as a design. Two designs
  of it were read with ADR-0403 and did not hold; the questions they leave, with the findings
  of those reads each comes from (first read 1 to 19, second read 1 to 28, in the pull request
  that added ADR-0403):
  1. **Who owns what a call leaves.** Held input goes with its connection (ADR-0288 §9); the
     clock's rate and the build banner stay in the window. Should everything a development
     client sets end with it, and through what: the connection's lease, a holder the state
     itself names, a session process the CLI keeps? What orders a release against a call
     queued through the same lease, and two holders whose lives overlap? (first read 7, 8;
     second read 1, 2, 3, 15, 20)
  2. **What a row says of it.** A column for what a call leaves, or a split of the rows that
     leave it only for some parameters (`clock.set` with a rate, a step or neither)? Which
     timeouts are retried and which calls sent again on a new connection, as one rule over the
     runtime, the driver and the CLI, with ADR-0238 §5, ADR-0288 §4 and ADR-0395 §4 restated
     whole? (first read 5; second read 5, 6, 9)
  3. **A front end that redials.** `flui mcp` dials again inside a call.
     What does it say when the connection that held
     state is gone, from what record of live holds, and how does it keep a reference minted by
     a process that was replaced from naming something else in the next? (first read 1;
     second read 4, 10, 14)
  4. **A front end that connects for each command.** What does `flui drive` do with a row that
     takes or releases state, with `flui drive call` for such a row, and with the one driver's
     seat a holding command occupies? (first read 1; second read 12, 13)
  5. **Events and recordings over MCP.** Rows arrive with no reader and queue without a bound
     in the client `flui mcp` had then. Which medium delivers them: a file the server
     writes, the revision's `subscriptions/listen`, polled journals? What marks a listened
     resource after a redial or an `events.gap`? Should the app refuse a filter for an event it
     sends unasked or never emits? Are resources and prompts wanted at all before a client
     opens such a stream? (first read 2; second read 11, 16, 27)
  6. **What a model may cause.** Which rows start a process, open another endpoint or send
     input through the operating system, given that the OS path is a parameter (`via`) of core
     rows and that `app.reload` runs a build? Which of them a server lists with no flag, and
     under which tier? Does `recording.start` keep text for a model? (first read 6; second
     read 7, 8)
  7. **Hints.** From which facts of a row each MCP hint follows, and that all four are always
     written, since an omitted one reads as true. (first read 5; second read 19)
  8. **Revisions.** Clients speak the handshake revisions; R29 asks for
     2026-07-28. Which does the adapter serve, and what does a client of the other get?
     (first read 13)
  9. **Observers.** How many recordings observers may hold beside the driver, and who counts
     them: the runtime, which owns the bound, or the service, which knows the role? (first
     read 5; second read 26)
  10. **The schema.** Whatever the record adds to a closed union of the wire (a handle kind, a
      kind of held state) is a break (ADR-0342): it is weighed there, with ADR-0403's 0.43 if
      it can be, or as a second break if not. (second read 17)
  That record is [ADR-0421](../../../adr/ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md), Accepted: a window's runtime owns every hold a client leaves, under the client's lease, which opens and ends by a command of the owner's inbox; a row states what it leaves and what authority it needs, and `repeats` is the one rule for a request sent again; a request the client stops waiting for is withdrawn; the hello names the run by its epoch, and a handle a front end shows carries a mark of it (ADR-0502); `session.holds` says what is held; `flui mcp` reads as an observer and keeps no record of holds, and `flui drive` keeps a hold only in a `flui drive session`. Its §11 answers each question by its number here, and its §12 states the rewrite of R28, R28a, R29, R29a, R30 and this card that the change building it makes, with every record, test and code user of the forms it removes.
- **Tracked from ADR-0403's last read.** Each is owed by the change that builds the part it
  names, and is not decided in ADR-0403:
  1. A Restart reload and the agent's service. Answered with `app.config` (§6): the loop's service
     outlives the application, the reading is taken from the configuration the entry handed over,
     and `installed` names the application's own hooks. (third read 4)
  2. A connection's hello after `Service::describe`. Answered with `app.config` (§6): the hello stays
     the copy it is, and `app.reloaded`, reported after the readings are replaced, tells a client
     to ask again. (third read 5)
  3. `recording.start`, `perf.start` and `events.subscribe` are read-only rows that leave
     state: a start that timed out is answered retry `soon` and a retry starts a second. With
     question 2 of "Open design", which ADR-0421 §4 answers; the rows keep their effect until the change that builds that section. (third read 7)
  4. The audits have no bound: `AuditParams` gains a `max_findings` and `AuditReport` an
     `omitted`, or the reads are shown to be bounded another way. With the audit tasks.
     (third read 13)
  5. `StorageDir` and `InstalledHook` are closed unions on the wire. Answered with `app.config`: a hook
     stated later is a new version, as for every vocabulary. (third read 15)
  6. The performance overlay's live state has no read; `app.config` answers what was
     configured. With the `overlay` rows. (third read 16)

### FD18. Inspector

- **Changes:** `tools/flui-inspector`, a FLUI app with material widgets, built on `flui-driver`:
  - linked tree panes for semantics, widgets, render and layers;
  - a presented-frame view with pick and highlight;
  - a properties pane;
  - a timeline of frames, journal entries and arena decisions;
  - a trace player.

  `flui inspect` launches it. `docs/testing.md` documents the CLI as the fallback when FLUI itself is
  broken.
- **Built:** the panes, the picture with pick and highlight, `flui inspect` and the documents.
- **Left:** the timeline (`events.subscribe` serves the frames; it wants the journal and the arena
  decisions as rows on the same clock), and the trace player over `flui_driver::trace`.
- **Done when:** its own scenario suite covers picking a node, linking trees and scrubbing a trace.
  It runs headless: the inspector draws with FLUI alone, so what a host adds is the gallery's to test.

### FD19. Gallery suite, deletions, docs (IC)

- **Changes:**
  - a test asserts every interactive node of the scenario apps carries an identifier; the
    scenario suite runs every gesture through each input path on each target, and includes the
    `a11y-audit` scenario and a seeded exploration run per target;
  - deleted: `tools/desktop-mcp`; the old gallery, probes, `tools/device-checks` and
    `cargo xtask device` went with #1827;
  - docs: `docs/testing.md` (a driver section replaces the live-test sections), `docs/crates.md`,
    `docs/platform-parity.md` and `docs/gaps.md` (no Android/iOS/web accessibility tree; no iOS
    Simulator input, D23), and the AGENTS.md command table.
- **Done when:**
  - the suite runs on every target the owner can reach;
  - each target has a parity row with the run date;
  - the `checks` job's docs steps (links and paths) are green.

### FD20. Performance

- **Status:** The runtime's part (its answers to the methods, and the rule this task names for the runtime) moved to docs/plans/specs/testing-platform/tasks.md TP2 by ADR-0400; the rest of this task stays open here.
- **Changes:**
  - the agent keeps per-frame `FrameSnapshot` samples and phase durations between `perf.start` and
    `perf.stop`, joined with the journal through `input_epochs`;
  - `PerfReport`: percentiles, dropped and janky frames against the ADR-0236 refresh period,
    input-to-present latency, the worst frames with phases;
  - `PerfBudget` keyed per target, and `perf.expect`; a target with no budget entry is
    cannot-verify.
- **Done when:**
  - a headless table over a known animation checks frame counts and phase work;
  - on W and A a scroll budget passes over 5 iterations (median of p95), and a build with an
    injected busy frame fails it;
  - dropped and janky frames are reported apart, and latency splits into its three phases with
    tagged states;
  - an unknown refresh period reports that jank cannot be judged.

### FD21. Accessibility audit (IC)

- **Status:** The runtime's part (its answers to the methods, and the rule this task names for the runtime) moved to docs/plans/specs/testing-platform/tasks.md TP2 by ADR-0400; the rest of this task stays open here.
- **Changes:**
  - `flui-semantics::audit` rules (unnamed, focus order with text direction, target size by
    `GestureSettings::min_target`, no alternative from the arena's recognizer registry);
  - `audit.accessibility` in the agent;
  - `audit.alternatives` composed in the driver (gesture vs alternative, compared by snapshot
    delta);
  - the `a11y-audit` scenario.

  `flui-testing`'s `assert_gesture_alternatives` and its minimum-target checks are rebuilt on the
  same functions.
- **Done when:**
  - one rule table covers an unnamed button, a reversed focus pair in LTR and in RTL, an undersized
    target, and a gesture-only control with and without its alternative;
  - the existing `flui-testing` alternatives tests pass unchanged on the new implementation;
  - the scenario runs over `interaction_gallery` headless and on W.

### FD22. Exploration

- **Status:** `flui_driver::Explore` and `flui drive explore` are built (design, "Exploration"). Left: the
  MCP tool, over a fresh start of the app for every run, since shortening needs one.
- **Done when:**
  - on a fixture with a planted defect, every seed of a fixed few finds it
    (`a_failure_is_shortened_to_the_steps_it_needs`);
  - shortening leaves the steps it needs, and they fail again when they are read back and taken in a
    fresh start (`steps_read_back_fail_again`);
  - the same seed on an unchanged build gives the same steps (`a_seed_decides_every_choice`);
  - the command and the tool answer the same steps, and write the test.

### FD23. Layout facts, assertions and lint

- **Status:** WCAG text contrast (`flui-rendering::audit`, the background read from the scene's
  paints) was built with docs/plans/specs/testing-platform/tasks.md TP2 (ADR-0400 §5); the rest of
  this task stays open here.
- **Changes:**
  - `flui-rendering::inspect` gains geometry facts: window-logical box after transforms, clip,
    parent layout kind and alignment;
  - `RenderParagraph` exposes ink bounds, line boxes, baselines, resolved style, alignment,
    ellipsis and line overflow, and painted colour as data;
  - the background colour beneath text comes from the scene's paints, and a text whose background
    they do not determine is not checked (ADR-0400 §5);
  - `flui-rendering::audit` holds the geometry rules: off centre, near-miss alignment, uneven gap,
    overlap, clipped and truncated text, outside window or safe area, WCAG contrast;
  - `layout.facts`, `layout.expect` (the CLI and MCP method; the Rust handle `expect(..)` is
    replaced by `Tester` reads, ADR-0400),
    `audit.layout` with per-app thresholds and waivers;
  - `audit.screen`, and `checked` and `not_checked` in `Report` with the verdict clause;
  - finding outcomes (`error`, `warning`, `needs_review`, `suppressed`);
  - the per-platform target-size profiles with the ATF exemptions;
  - contrast at the WCAG large-text thresholds (24 px, 18.66 px bold), the ratio compared exactly;
  - `hit_region`, `duplicate_bounds`, `duplicate_name`, optional `non_text_contrast`;
  - `audit.text_scale` through the preferences override;
  - `benches/layout_defects/` with `cargo xtask layout-benchmark`.
- **Done when:**
  - one rule table covers each fixture with a planted violation and its corrected twin, the twin
    producing no finding;
  - the contrast boundary is pinned at 4.4 vs 4.6;
  - RTL mirrors leading-edge alignment;
  - an assertion failure prints measured numbers;
  - `audit.screen` lists unavailable rules under `not_checked`, and the report is not `pass`;
  - on W, `audit.screen` over `interaction_gallery` and Notes gives no unwaived finding, or files
    the real ones it finds as defects.

### FD24. Layout snapshot and annotated capture

- **Changes:**
  - `layout.snapshot` (JSON per window: identified and role-and-name nodes with rect, ink bounds,
    baseline, font, colours, truncation);
  - `layout.expect_snapshot`, with geometric and ΔE tolerances, a numeric per-node diff, and
    baselines `<name>/<backend>-<os>.layout.json` under the explicit-update rule;
  - `layout.annotated_screenshot`, drawing boxes, centre lines, baselines, gaps and findings over a capture.
- **Done when:**
  - a 1 px glyph shift within tolerance passes, and a 6 px move fails with the diff naming the
    node and the delta;
  - an annotated capture of a planted off-centre label shows the finding's numbers at the label,
    checked by a readback sample at the overlay's centre line.

### FD25. Parity coverage

- **Changes:**
  - scenarios declare `proves` rows by the row keys of `docs/platform-parity.md`;
  - `flui drive report --parity` prints the proven cells;
  - `cargo xtask parity` (in `checks`, so CI gates it) parses the matrix and refuses a ✅ citing no
    scenario run, or a scenario that does not exist or does not declare the row. Drivable rows with
    no scenario are listed as warnings until FD19, and as errors after;
  - `docs/gaps.md` entries name their closing scenario.
- **Done when:**
  - the gate's self-test finds its planted cells;
  - the current matrix passes with existing ✅ cells mapped to the scenarios that reproduce them,
    or downgraded to 🟡 with a note when none does.

### FD26. Self-contained

- **Changes:**
  - `baseline.list|accept|reject` and `flui drive baselines review` (list-only under `CI`); the
    inspector's Review view (built in FD18 on these methods);
  - `report.write`: a self-contained `report.html` with inline assets under a size cap,
    `junit.xml` (`cannot_verify` as `skipped` with its reason, `flaky` marked), and
    `findings.sarif` with rule ids, node refs and creation sites where recorded;
  - `device.*`: AVD and simulator lifecycle in the Android and iOS lanes, with
    `flui-cli/src/commands/emulators.rs` reduced to a front end on them, and named device profiles
    in scenario matrices;
  - `--repeat N` with per-check pass rates and worst-outcome verdicts;
  - `--offline`, which refuses every fetch and prints install hints;
  - a dependency test that fails on any network client besides the chrome lane's `ureq`.
- **Done when:**
  - accepting a reviewed `.new` rewrites exactly that baseline, and rejecting deletes only the
    `.new`;
  - the HTML report opens from disk with no network access (checked by a headless Chrome run with
    networking disabled);
  - JUnit and SARIF validate against their schemas;
  - an AVD named in a matrix is created and booted from nothing on A's host;
  - a check that passes 2 of 3 repeats reports `flaky` with its rate and the worst verdict;
  - `--offline` with no ChromeDriver cached is cannot-verify with the hint;
  - adding `reqwest` to the crate fails the dependency test.

### FD30. Creation sites and tree context on errors

- **Left:** the context flows into the driver's error details and trace rows.
- **Done when:** a driver error for a failing node carries its ancestor path and creation site, and
  its trace row carries the same.
