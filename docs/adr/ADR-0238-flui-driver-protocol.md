# ADR-0238: One driver protocol and one `flui-driver` crate for tests, people and agents

- **Status:** Accepted (2026-10-20)
- **Date:** 2026-10-17
- **Revised:** 2026-12-23 (§4: how the app's generational id is written, `e12.3`), 2026-12-24 (§4:
  a bare string is a text criterion; §10:
  exploration is a type of the driver over its methods, what it finds is kept as steps, and a run
  serves it as `app.explore`), 2026-12-28 (§10:
  one method, `audit.screen`, runs every rule over a window, those of layout among them, and the app
  answers it), 2026-12-29 (§10: what a target is judged by; an exploration audits each screen it comes by),
  2026-12-30 (§10: a gesture without another way is a rule of a screen, and no method compares the two, ADR-0596;
  `app.check`), 2026-12-31 (§10: controls that share a name or their place, and edges that nearly line up)
- **Supersedes in part:** [ADR-0080](ADR-0080-agent-protocol-desktop-contract.md): the desktop
  MCP server as the backend of the wire contract (retired), the closed error-code list (four codes
  added), and the session-handle spelling of elements across windows. The rest of ADR-0080 stays:
  its vocabulary, typed replies widened with an error branch, outline as the default reading,
  `effect`, `retry` and `readback_failed`.
- **Superseded-by:** [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  for the `xtask workspace` gate only (Decision): the rule stands and its reader confirms it; and
  [ADR-0395](ADR-0395-a-rebuild-is-shown-over-the-app-it-will-replace.md) for §1's list of
  effect classes and §5's resend sentence only: `Annotates` is a fourth, which an observer may
  call, and no call that changes the app (`acts` or `destructive`) is resent on timeout; and
  [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  for §5's last sentence and §6's "the driver repeats" on the synthetic and semantic paths (§2),
  §9's `Element`, `expect` and its Rust front end as the way a test is written (§1), and §10's sentence on where the audit rules live: each
  lives with its facts, target size in `flui-semantics` and contrast in `flui-rendering::audit`
  (§5); and
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) for §1's
  form of a wire name (`group.verb`) and of a tool name (`group_verb`), §9's tier name `session`
  and the names its core set spells (the set and its bound of 13 stand), and the method names
  §10 and the Consequences spell only: a name is `group.member`, its group a subject or an
  instrument of a closed table, and the tier is `control`; and
  [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)
  for §5 and §9 only: a lease in the window's runtime holds what a client's call leaves, and
  resending and tool hints follow each method's `leaves` (ADR-0421 §12); and
  [ADR-0531](ADR-0531-the-driver-speaks-to-chrome-over-its-own-pipes.md)
  for §12 only: Chrome alone is needed, no ChromeDriver, and the driver has no network client; and
  [ADR-0565](ADR-0565-a-render-id-carries-its-owners-seal-above-its-count-and-resolves-in-no-other-owner.md)
  for §4's sentence on a handle's suffix only: the suffix is the element's count, where that is
  not 1; and
  [ADR-0610](ADR-0610-what-a-test-run-would-change-waits-in-one-store-and-is-taken-as-it-was-seen.md)
  for §10's clause on the parity rows a scenario declares, and for §12's sentence that review, reports,
  device lifecycle and flake triage are driver methods, only
- **Settles:** the still-Proposed items of [ADR-0095](ADR-0095-agent-protocol-schema-crate.md)
  §1 (finder criteria, handle kinds, `effect` as a schema type, event shapes), §3 (`flui mcp` and
  the handle table across windows) and §5 (one finder shared by tests and agents). §4's projection
  stays as ADR-0095 wrote it and becomes a driver method.
- **Related:** [ADR-0239](ADR-0239-every-debug-app-hosts-the-driver-agent.md) (the app's half),
  [ADR-0240](ADR-0240-semantics-identifier.md), [ADR-0241](ADR-0241-driver-trace-format.md),
  [ADR-0215](ADR-0215-input-recording-and-backend-conformance.md),
  [ADR-0081](ADR-0081-workspace-tiers-and-reach-facts.md),
  [ADR-0082](ADR-0082-platform-api-contract-crate.md)
- **Spec:** [flui-driver](../plans/specs/flui-driver/design.md)
- **Amended:** 2026-11-03 — a hello names its role, `driver` or `observer`, one driver is
  admitted at a time, and a fifth code, `not_driver`, refuses another driver and an observer's
  act ([ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) §8).

## Context

Three stacks drive FLUI apps and none of them composes with the others:

- `tools/desktop-mcp`, since deleted, observes any Windows app from outside, through MCP;
- the devtools agent serves one app's semantics from inside it (`windows`, `read`, `act`,
  `motion`);
- the [xtask device drivers](https://github.com/vanyastaff/flui/blob/e8a42673ad23a2e88614940a266cd01224dcb25f/tools/xtask/src/device.rs) each hand-roll their input, their result channel and their verdict
  format, together with Python and Swift scripts.

Rust tests use a fourth shape again, `flui-testing`'s AccessKit queries. ADR-0080 made MCP the wire
and ADR-0095 made `flui-protocol` its schema, but neither gives the operations a test needs beyond
reading and acting: locating, waiting on frames, synthetic and real input with verified effect,
trees other than semantics, pixels and recordings. Nor does either let one definition serve a Rust
API, a CLI and MCP.

## Decision

1. **One method table.** `flui-protocol` (schema `0.5`) defines every operation as a sealed
   `Method` with a wire name (`group.verb`), the side that serves it (`Agent`, `Driver` or
   `Lane`), an effect class (`ReadOnly`, `Acts`, `Destructive`) and typed `Params`/`Output`. The
   generated `METHODS` list is the single source of the MCP tool list (deterministic order, tool name
   `group_verb`, schemas from `schemars`, annotations from the effect class), the CLI's subcommands
   (`flui drive <group> <verb>`, plus `flui drive call <method> --params <json>` for every method),
   the agent's dispatch and the schema golden file. A test fails when a method lacks a CLI subcommand
   or an MCP tool.
2. **Envelope.** NDJSON lines of at most 1 MiB: a `hello` with token, protocol version and client;
   then `{id, method, params}` requests answered by `{id, result}` or `{id, error}`, and
   `{event, params}` after `events.subscribe` (WebDriver BiDi's shape). A binary payload is one
   length-prefixed frame right behind the line of the result that announces it (`blob`), and opens with a
   zero byte, which no line does; a page's script takes strings, so there it is the frame's base64.
   MCP's JSON-RPC exists only in the `flui mcp` adapter.
3. **Errors.** ADR-0080's error object and codes stay, and four codes are added:
   - `ambiguous`, with `candidates`;
   - `not_actionable`, with `failed: attached | visible | stable | enabled | receives` and
     `covered_by`;
   - `stale`, a handle of an earlier generation that cannot be resolved;
   - `version`, no shared protocol version.

   A reader that predates them reads `platform`. `not_supported` names the missing `capability`.
4. **Locators, not handles, are what callers write.** A `Locator` is role, name, value and
   description (`exact`, `contains`, `prefix`, optionally case-insensitive; a bare string is the
   whole text, as a caller writes it first), `identifier`
   (ADR-0240), state filter, `within`, `has`, window and `pick`. `pick` defaults to strict: an
   action through a locator with several matches fails `ambiguous`. A locator is re-resolved at
   every use. A resolved element is an `ElementRef` (`w3/e12`), whose element part is the app's
   generational id: its place, counted from 1, and behind a dot which of the elements that stood in
   the place it is, where that is not the first (`e12.3`). A region that a render object marks inside
   itself, such as a link in a text or a bar of a painted chart, has places numbered apart and an `r`
   behind its own (`e12r`). A window's handle is written in the same way.
   So most handles are as short as the tree is small, which a model pays for in every line it reads.
   Across windows the window part disambiguates, which is the handle table §3 of ADR-0095 left open.
   The app mints every id; clients and the MCP adapter never do.
5. **Input paths are explicit.** Every action names `semantic`, `synthetic` or `os`. A session has a
   preferred path, `synthetic` by default on every target. Each result names the path used and
   its `effect`, and `require` refuses a fallback. OS input is opt-in and never takes a
   developer's desktop unasked:
   - it is announced before the first event (devices and estimated duration);
   - any input the lane did not inject aborts the run, releases everything and ends it
     `cannot_verify` (`interrupted_by_user`);
   - a lane that cannot tell the user's input from its own refuses OS input on a shared desktop;
   - the session and report name an isolation mode (Windows Sandbox or a second session, Xvfb or a
     separate seat, an emulator, the Simulator, headless Chrome) or `shared`. For `os` input, `ran`
     means the app was delivered all of it, by its journal's count of each kind and of the text typed
     before and after; otherwise the effect is `may_have_run`. Scrolls are `ran` once one arrived,
     since a host hands the app the ones of one turn as one, and the counts name no sender, so input
     that arrives late from an earlier act counts too. An `Acts` method is never resent on timeout.
     Input is a typed per-device action sequence in BiDi `input.performActions` form (pointer:
     mouse, touch or pen; wheel; keys; text; IME; trackpad). Gestures (`element.tap`, `drag_to`,
     `pinch`, …) are driver methods composed from locate, actionability, perform and observe.
6. **Actionability before pointer input.** The app answers attached, visible, stable over two
   frames, enabled and receives (its hit-test at the point reaches the element) in one frame.
   The driver repeats until the action's timeout, and `force` skips all but attached.
7. **Waits are conditions on the frame and event timeline.** `wait.until` takes a `Condition`:
   appears, gone, matches an expectation, settled, N frames, an event, a count of delivered input,
   `all`, `any`. The app evaluates it at frame boundaries and after input. A timeout answers the
   last observation and the unsettled causes. Retrying assertions are waits, not client polls
   (default timeout 5 s).
8. **The crate.** `flui-driver` is a new published crate in tier H, between `flui-app` and
   `flui-cli`, versioned `0.N` (Evolving). It depends on `flui-protocol`, on `flui-testing` behind
   `headless`, and on OS crates for its lanes. It never depends on `flui-native` or `flui-app`.
   Its `allowed-dependents` are `flui-cli`, tools and dev-dependencies, so no framework crate can
   link it. ADR-0082's rule, that OS types stay inside `flui-native`, governs framework crates;
   `flui-driver` is a client that is never linked into an app, which is why its OS code is allowed.
   If `cargo xtask workspace` refuses an Evolving crate in tier H, the implementing PR amends
   ADR-0081's kind table here rather than reshaping the crate.
9. **Front ends.** The Rust API (`Driver`, `Window`, `Element`, `expect`), `flui drive` and
   `flui mcp` (MCP revision 2026-07-28) all call the same driver methods. The MCP adapter keeps no
   handle state.
   - Each method has a tier. MCP lists a core set of at most 13 tools by default: launch, close,
     list windows, read, locate, act, tap, type, keys, scroll into view, wait, capture, audit a screen. The rest
     sit behind `--caps` groups (`session`, `input`, `inspect`, `pixels`, `record`, `perf`, `audit`,
     `explore`, `layout`, `vision`, the last holding coordinate targets).
   - After an action, the reading is a snapshot delta by default (appeared, gone, changed against
     the action's starting revision). The full outline and none are options.
10. **Checks beyond correctness have the same front ends.**
    - `perf.start`/`stop`/`expect`: frame times, dropped and janky frames against the refresh
      period, input-to-present latency from the routing of an input to the platform's showing of
      its frame (ADR-0347), the views that took the longest to build and what asked for them
      (ADR-0448 §4), per-target budgets. A target without a
      budget is cannot-verify.
    - `audit.screen`: every rule that reads one window as it stands, in one method the app answers.
      The caller names the rules, none meaning all, and the report says what was checked and what was
      not: a rule asked for that did not run keeps it from `pass`. A rule lives with its facts:
      - names, target size and a control nobody can reach in `flui-semantics`, over the published
        tree; a target by what a pointer reaches of it once it is scrolled into view, which
        `flui-rendering` answers, since it knows which clip moves with a scroll and which stays;
      - text contrast in `flui-rendering`, over the frame's draw commands;
      - content with no room and a cut text in `flui-rendering`, over the committed layout. A box
        answers `RenderBox::content_fit`: whether its children are meant to stand inside it, or
        that a text of its own has no room and nothing says so. The walk compares the children's
        laid-out rects with the box, over what the last frame shows. A box that answers nothing is
        not judged, so a `Stack` with a badge past its corner, an `OverflowBox` and an
        `UnconstrainedBox` raise nothing.
      A text painted past its box is content with no room; one its own overflow clips is cut. A control is
      out of reach only where the tree is sure of it: no size, or outside the window with no scrollable
      above and no popup under it.
      A control the keyboard does not reach takes no focus, and does not publish the keys that do the
      same (`keyboard_shortcut`), nor stands in what publishes a menu and the key that opens it, as a
      selection toolbar does.
      Tab goes back in the reading order where the element a step of it lands on is read before the one it
      leaves (ADR-0575), judged in the scope Tab moves in by its policies; a link of
      `FocusTraversalOverrides`, a step out to the control that holds the one it leaves,
      and one inside a selectable text are no steps back.
      The label of a control is off its centre where the control shows one text, upright, in a box drawn by
      the control or by what it fills, and both its lines and its letters stand more than a pixel to the
      same side of the middle of that box, up or down, by no more than four
      (`PipelineOwner::labels_off_centre`, over what ADR-0582 measures): a fixed height that does not centre
      its text. The pixels are the label's own, so a control shown scaled is judged as at rest. Words with no
      such box, a link on a card or a tab whose room for a finger is larger below, have no middle a person
      sees and are not judged, and neither the page around a button nor its focus ring is that box; nor is a
      control judged that is off, which publishes no action. A box that keeps more than two pixels at one edge
      for a border or an indicator is found, and a test names it. A label further off than four stands there on
      purpose, at the top of a tall tile; and left and right are not judged, since a button keeps more room
      beside its icon on purpose.
      Two controls share a name where one is read right after the other with nothing said between them, and role,
      name and description are the same. In a list whose rows say what they are of, "Delete" after "Eggs" is told
      from "Delete" after "Milk", so it is no finding, where Android's framework reports every pair of a screen.
      A control is covered where the controls over it leave no square of 24 logical pixels to press, or of
      half its own width or height where that is less: those in it, since they take the press they share, and those beside it a hit test
      gives the press to. Not compared are two that scroll apart, a floating button and the row of a list under it;
      a control over the whole of its window or popup, which is there to take every press; and
      a control shown turned, which does not fill its bounds. A row a press on itself does nothing to, as one of a
      tree that is opened and selected by what it holds, is not covered by that.
      A neighbour nearly lines up where it shares no line with the others in its row or column (an edge, the
      middle, a baseline) and is off by more than half a pixel of their parent's and no more than four from one that two of them
      share, all of whose boxes their parent did line up (`PipelineOwner::near_misses`): a point in a `Stack` is
      where its data puts it. Judged pair by pair the gallery's pages have 172 of them, nearly all
      two texts whose middles fall close by chance; asked of a line two others share they have none.
      The end of every test runs eleven of them (`EndChecks::RULES`), all but `target_size` and `text_contrast`.
      Not rules, since each reports what screens do on purpose:
      siblings that overlap and leave each other room; one gap unlike the others, which 138 lines of
      the gallery's 110 pages have, a heading over its text among them; and an ellipsis, which says itself that
      the text goes on. Whether gaps are alike a test asks (`Tester::expect_even_gaps`). A test that breaks a rule
      on purpose names it (`Tester::expect_finding`), and fails
      once the rule finds nothing.
    - Exploration (`flui_driver::Explore`): steps nobody wrote with what must hold after each, and the
      failing ones shortened to those the failure needs. It starts the app for each of its runs, so it is
      a type over the methods and no method of a running app; the steps reproduce what it found, not the
      seed. `flui drive explore` runs it over a project's application, and `flui run --agent` serves it as
      `app.explore`, a method of the run as `app.reload` is (ADR-0401), over processes of its own.
      Both audit every screen the search comes by (`Explore::audits`), each different one with text of twice its
      size too (`Explore::at_larger_text`), and tell each kind of defect once, with
      its element and the shortest way there. A defect is no failure: it ends no search and changes no verdict.
      To set the size of text is a step like any other, so the way to what it breaks is replayed and shortened, and
      a test written of it, without a rule of its own.
      `app.check` is an exploration that measures too: it answers one report with a score, and what is new
      since an earlier check of the run, and `flui check` prints that report for a person.
    - `layout.*`: exact facts of what a frame draws and by whose doing it stands there (ADR-0582); a
      whole layout is kept and compared from the semantics tree (ADR-0589). Findings come from facts,
      never from looking at an image.
    - Scenarios declare the parity rows they prove, and `cargo xtask parity` refuses a ✅ cell in
      `docs/platform-parity.md` that cites no scenario run.
11. **OS-lane determinism is a rule.**
    - A scenario fixes its window size and refuses another.
    - A lane sends single-step moves separated by explicit pauses, never an interpolated
      multi-step move.
    - Each lane declares its replay fidelity (exact positions, or order and kinds only); replay and
      golden holds compare positions only where the lane is exact.
12. **Self-contained.**
    - Every method works offline, with no account, hosted service, telemetry or AI model; an
      agent is an optional user, never part of a check.
    - The only outside tools are the platform vendors' own (Android SDK, Xcode, Chrome and its
      ChromeDriver), each overridable by a local path.
    - Baseline review, HTML, JUnit and SARIF reports, device lifecycle and flake triage are
      driver methods.
    - A dependency test refuses network clients other than the ChromeDriver fetch.
13. **`tools/desktop-mcp` is deleted.** It was not generalized: its OS input safety rules,
    worker model, UIA backend and error mapping moved into `flui-driver`'s Windows lane, and FLUI
    drives FLUI apps only.

## Consequences

- One finder serves `flui test`, the CLI and agents with one meaning (ADR-0095 §5), now resolved in
  the app (the agent read of `flui-semantics`), not re-implemented per client.
- Schema `0.5` renames the agent ops (`semantics.read`, `semantics.act`, `motion.set`,
  `windows.list`); pre-1.0 the rename is a `version::BREAKING` entry citing this ADR.
- The xtask device drivers and the scripts under [`tools/device-checks/`](https://github.com/vanyastaff/flui/tree/e8a42673ad23a2e88614940a266cd01224dcb25f/tools/device-checks) are deleted once their
  scenarios run on `flui-driver`.
- A coordinate in a public call is the exception: points exist (`Target::Point`) but are never
  produced by codegen from a locator-based trace.

## Alternatives considered

- **Grow desktop-mcp.** Rejected: it sees from outside only, has no widget, render or frame
  knowledge, and an MCP-shaped core would make Rust tests speak MCP.
- **JSON-RPC 2.0 end to end.** Rejected: the app would carry MCP-adjacent framing for no client
  but the adapter.
- **Client-side locator resolution over a fetched tree.** Rejected: waits would poll, a tree read
  per check is large, and check-then-act would span frames.
- **Regex in `TextMatch`.** Rejected: it brings a regex engine into every debug app for little a
  test needs; `contains` and `prefix` cover the cases seen in the suites.

## Verification

- `cargo nextest run -p flui-protocol`:
  - schema golden `protocol-0.5.json`;
  - 0.4 contained in 0.5 except the listed renames;
  - `METHODS` covered by the CLI and MCP.
- `cargo nextest run -p flui-semantics agent`: the locator and actionability tables.
- The new driver crate's headless suite (feature `headless`): the spec's failure matrix
  and every gesture through `semantic` and `synthetic`.
- Each lane's scenario on its platform, listed in the PR that lands it.
