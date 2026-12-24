# flui-driver: design (level 1)

- **Status:** approved by the owner (2026-10-20)
- **Date:** 2026-10-17
- **Requirements:** [requirements.md](requirements.md). **Tasks:** [tasks.md](tasks.md)
- **ADRs:** [ADR-0238](../../../adr/ADR-0238-flui-driver-protocol.md),
  [ADR-0239](../../../adr/ADR-0239-every-debug-app-hosts-the-driver-agent.md),
  [ADR-0240](../../../adr/ADR-0240-semantics-identifier.md),
  [ADR-0241](../../../adr/ADR-0241-driver-trace-format.md),
  [ADR-0242](../../../adr/ADR-0242-typed-inspect-and-tracing-conventions.md),
  [ADR-0400](../../../adr/ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (the Rust front end is `flui_testing::Tester` over the driver's `Device`)
- **Market survey:** [2026-10-18](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/2026-10-18-flui-driver-market-survey.md). It
  covers AI design agents, layout and visual verification, automation tools, computer-use and MCP
  servers, and performance and exploration tooling; its corrections are folded in here.
- **Prior art read** ([checklist](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/2026-10-17-flui-driver-prior-art.md); primary
  sources, 2026-10-17): Playwright (locators,
  actionability, web-first assertions, `toHaveScreenshot`, trace, wire protocol), W3C WebDriver BiDi
  (Editor's Draft 2026-10-08), Flutter `flutter_driver` and `integration_test`, Appium with
  UiAutomator2 and XCUITest, Apple XCUIAutomation, AccessKit and `accesskit_consumer`,
  kittest/egui_kittest, Playwright MCP, Windows-MCP, Slint's testing backend and in-app MCP server,
  Masonry `TestHarness`, GPUI `TestAppContext`, `iced_test`, and MCP revision 2026-07-28. Sources
  are cited inline where a decision leans on them.

## Shape in one picture

```text
 flui_testing::Tester ─┐   flui drive (CLI) ─┐   flui mcp (stdio) ─┐
            ▼                        ▼                        ▼
   ┌─────────────────────── flui-driver ──────────────────────────────┐
   │ Device ─ Target ─ lanes             (sync, typed; a Connection)  │
   │ method table (flui-protocol) · waits · actionability · effects   │
   │ pixels (capture, baselines, predicates) · trace writer/replayer  │
   │ ┌──────────────┐ ┌──────────────────────────────────────────────┐│
   │ │ transport    │ │ Lane: windows · macos · x11 · wayland ·      ││
   │ │ socket|bidi  │ │       android · ios_simulator · chrome       ││
   │ │              │ │ (real input, OS a11y read, OS capture,       ││
   │ └──────┬───────┘ │  launch and process ownership)               ││
   └────────┼─────────┴──────────────────────────────────────────────┘┘
            │ NDJSON, method table subset "served by agent"
   ┌────────▼───────────── the app (debug, or `driver` feature) ──────┐
   │ flui-app agent endpoint ─► DevAgentHost ─► UiRuntime owner inbox │
   │ frame-boundary execution: locate · wait · read trees · inject    │
   │ synthetic input · actionability facts · capture presented frame  │
   │ · input journal and recording taps · events                      │
   └──────────────────────────────────────────────────────────────────┘
```

The app knows the truth: its trees, its frames, the input it actually received, the pixels it
presented. The driver composes that truth with what only the OS can do: deliver real input, read
what assistive technology sees, capture what the compositor shows, own the process. Every front
end calls the same driver methods. A headless run is not a lane of the driver: it is
`flui_testing::Tester` over `flui_testing::Headless`, which speaks the same method table to the
agent in the same process (ADR-0400 §1).

## Options considered

| Option | For | Against | Verdict |
|---|---|---|---|
| **A. Grow `tools/desktop-mcp`** into every platform | Its safety rules and error model are proven on Windows | Black box only: no widget or render tree, no frame-timeline waits, no presented pixels. MCP-shaped core, so Rust tests would speak MCP. A tool crate, not publishable | Rejected (D1, D8) |
| **B. In-app only** (Flutter `integration_test`) | One process, deterministic, works on device farms | Never proves the OS delivers input. Flutter kept `flutter drive` for exactly that host-side role | Rejected (D1) |
| **C. Agent in the app plus OS lanes in one client crate** | The app answers what only it knows; lanes prove delivery; one protocol for the three front ends; a headless run speaks it to the same agent through `flui_testing::Headless` (ADR-0400) | Two halves to version together; the app gains a local endpoint in debug builds | **Chosen** |
| **D. MCP inside the app** (Slint's `SLINT_MCP_PORT`) | Zero client code for agents | Every app carries an MCP SDK and an HTTP port; Rust tests would speak MCP; ADR-0095 already rejected it | Rejected |

Within C, the in-app server's home is the open question that ADR-0095 §3 had settled differently. That
section put the server in `flui-devtools`, installed only by app code. Then no example is drivable as
built (requirements R3), and Android and web drive no hook. ADR-0239 moves the server into
`flui-app`, active under `debug_assertions` or the `driver` feature, and makes every host drive it.

## Crates and placement

| Piece | Where | Why |
|---|---|---|
| Wire types and the method table | `flui-protocol` (tier C), schema `0.5` | The one contract the three front ends and the app share (ADR-0095 §1 stays: no upstream types, `serde`/`schemars` behind features) |
| Locator resolution, actionability facts, wait evaluation over semantics | `flui-semantics` (`agent` module, beside `read_wire`) | Pure functions over the published tree, so they are testable without a runtime |
| Element-tree inspection | `flui-view` (`inspect` module) | Only the element tree knows views, keys and element kinds; no public dump exists today |
| Render and layer inspection | `flui-rendering`, `flui-layer` (non-test `inspect` modules; the existing `testing::inspect` builds on them) | Same, for their trees |
| Owner-side agent ops (frame-boundary execution, input injection, journal, waits, events) | `flui-runtime` (`ui_runtime::agent`, extended) | It owns the owner inbox and the frame transaction |
| Endpoint server, transports, launch contract, presented-frame capture | `flui-app` (`app::agent`) | The composition root owns windows, the raster lane and the platform; ADR-0239 |
| Client: `Device`, transports, lanes, pixels, trace, reports | **`flui-driver`**, new, tier H between `flui-app` and `flui-cli`, published, Evolving `0.N` | It depends on `flui-protocol`, whose `client::Connection` `Device` implements, and has no edge to `flui-testing` and no `headless` feature (ADR-0400 §1). It never depends on `flui-platform` or `flui-app` |
| CLI `flui drive …`, `flui mcp`, `flui inspect` | `flui-cli` | The `flui` binary is the user's entry point |
| MCP adapter | `flui-driver`, feature `mcp`, its JSON-RPC written by hand | Reused by `flui mcp` and testable without the CLI; `rmcp` is async over tokio, for blocking code that makes a call at a time |
| Inspector | `tools/flui-inspector`, an application on the facade and `flui-driver` | Dogfoods FLUI (D10) |
| Device scenarios | `tools/xtask/src/device/` (scenarios on `flui-driver`) | `cargo xtask device <check>` stays the entry point |

`flui-driver` holds OS code (`windows`, `objc2-*`, `x11rb`, `atspi`, `reis`, `tungstenite`). ADR-0082
keeps OS types inside `flui-platform` *for framework crates*. `flui-driver` is a client of the app,
never linked into it, and no framework crate depends on it. ADR-0238 records that the rule stays
enforceable: `cargo xtask workspace` gets `flui-driver` an `allowed-dependents` list of `flui-cli`,
the tools and dev-dependencies only.

## The protocol (ADR-0238)

### Envelope

NDJSON lines of at most 1 MiB on every byte transport. A binary payload (the pixels of a capture) travels as
one length-prefixed frame right behind the line of the result that announces it (`"blob": {"id", "bytes",
"media"}`), so an image is never base64-inflated inside a JSON line. Its first byte is zero, which no line
begins with, so a reader tells the two apart (`flui_protocol::framing::FrameReader`) and one that wants no
payload passes over it. A page's script takes strings, so there the frame is its base64, since BiDi has
no binary frame either.

```text
→ {"hello":{"token":"…","protocol":"0.70","client":"flui-driver/0.1.0"}}
← {"hello":{"protocol":"0.70","epoch":"3k7f2m9","app":{…},"capabilities":{…}}}
→ {"id":7,"epoch":"3k7f2m9","method":"element.locate","params":{…}}   (another run answers `stale`)
← {"id":7,"result":{…}}            | {"id":7,"error":{"code":…,"message":…,"retry":…,"effect":…}}
→ {"cancel":7}                             (nobody waits for request 7: it does not run if it had not begun)
← {"event":"window.frame","params":{…}}   (only after events.subscribe)
```

The shape is BiDi's (`id`/`method`/`params`; result or error; events by name), which the web lane
speaks anyway. It is not JSON-RPC 2.0: MCP's JSON-RPC lives only in the `flui mcp` adapter. Errors
keep ADR-0080's object, and ADR-0238 adds four codes:

- `ambiguous`: carries `candidates`, the first 10 outlines.
- `not_actionable`: carries `failed: attached | visible | stable | enabled | receives` and
  `covered_by`.
- `stale`: an element handle from an earlier generation that is still unknown after re-reading
  (distinct from `gone`, whose node the agent saw removed).
- `version`: client and app share no protocol version.

An older reader still reads every new code as `platform` (ADR-0095 versioning rule).

### The method table

The names, groups and tiers below are ADR-0403's, built in protocol 0.43, and since 0.55 the tools of
`flui mcp` are read from the table too. The reads of ADR-0403 §6 came with 0.67; a type
or a test this spec cites as evidence is spelled as the code spells it.

```rust
// flui-protocol::method
pub trait Method: sealed::Sealed + 'static {
    /// "element.locate": the wire name, the CLI path (`element locate`) and the MCP tool
    /// ("element_locate").
    const NAME: &'static str;
    const SERVED_BY: ServedBy;      // Agent | Driver | Lane | Supervisor
    const EFFECT: MethodEffect;     // ReadOnly | Annotates | Acts | Destructive
    const TIER: Tier;               // where a front end lists it
    type Params: Serialize + DeserializeOwned + JsonSchema;
    type Output: Serialize + DeserializeOwned + JsonSchema;
}
pub const METHODS: &[MethodRow] = …;   // one list; generated by the same macro
```

The trait is sealed, so the table is closed. `METHODS` drives the MCP tool list (sorted,
deterministic), the CLI subcommand coverage test, the schema golden file and the agent's
dispatch. A unit test fails when a method lacks a CLI subcommand or an MCP tool (R28).
`ServedBy::Agent` methods are what the app's
endpoint answers. `Driver` and `Lane` methods are composed in `flui-driver`'s `Device`, so the
app never sees `launch`, OS input or baseline comparison.

A group is a subject, an instrument, an examination or a lane (ADR-0403 §1), and a method is
placed by that record's procedure.

| Group | Kind | Methods (`ServedBy`) |
|---|---|---|
| session | subject | `session.attach`, `session.capabilities`, `session.close` (D) |
| app | subject | `app.launch` (D); `app.reload` (the supervisor, ADR-0401); `app.build`, `app.config` (A) |
| window | subject | `window.list`, `window.placement`, `window.environment`, `window.snapshot`, `window.screenshot`, `window.rendered_screenshot`, `window.announcements` (A) |
| element | subject | `element.locate`, `element.locator`, `element.actionability`, `element.perform_action` (A); `element.tap`, `element.double_tap`, `element.long_press`, `element.drag_to`, `element.fling`, `element.swipe`, `element.pinch`, `element.scroll_into_view`, `element.scroll_until_visible`, `element.type_text`, `element.press_keys` (A on the synthetic and semantic paths: the agent locates, checks actionability at each frame boundary and injects in the turn the check passed (ADR-0400 §2); D on the `os` path: locate → actionability → `input.perform_actions` → observe) |
| input | instrument | `input.perform_actions` (D: chooses the path); `input.inject` (A, synthetic); `input.journal`, `input.release_actions` (A) |
| events | instrument | `events.subscribe`, `events.unsubscribe` (A) |
| clock | instrument | `clock.set` (A; ADR-0176's operation) |
| overlay | instrument | `overlay.show_build_status` (A; ADR-0395) |
| perf | instrument | `perf.start`, `perf.stop` (A: frame and journal samples over the span); `perf.expect` (D: budget assertion) |
| recording | instrument | `recording.start`, `recording.stop` (A, for the input and native layers) |
| inspect | examination | `inspect.widget_tree`, `inspect.render_tree`, `inspect.layer_tree` (A) |
| audit | examination | `audit.accessibility` (A: static rules over the published tree); `audit.alternatives` (D, acts: performs each gesture's alternative and compares effects); `audit.layout` (A); `audit.text_scale` (D, acts: it changes the text scale and restores it); `audit.screen` (D: layout and accessibility, with checked and not-checked lists) |
| wait | examination | `wait.until` (A for app conditions; D adds a wall-clock or virtual deadline); `wait.settled`, `wait.frames` (A) |
| os | lane | `os.snapshot`, `os.compare_projection`, `os.perform_actions`, `os.screenshot` (L) |
| device | lane | `device.list`, `device.create`, `device.boot`, `device.wipe`, `device.shutdown` (L) |
| layout | reserved | `layout.facts`, `layout.snapshot` (A); `layout.expect`, `layout.expect_snapshot`, `layout.annotated_screenshot` (D) |
| pixels, baseline, trace, report | reserved | `pixels.capture` (a capture the app answered, as a trace names it), `pixels.capture_stable`, `pixels.expect_baseline`, `pixels.check`; `baseline.list`, `baseline.accept`, `baseline.reject`; `trace.replay`, `trace.codegen`; `report.write` (D) |

`window.screenshot` is the last presented frame's image (ADR-0472) and
`window.rendered_screenshot` the layer tree
rendered again; the lane's capture is `os.screenshot`. An examination group's rows share one
output type, and one that must drive the app to judge it acts. A reserved group joins
ADR-0403's table of groups, with its kind, in the record that lands its first row. The names
are listed in `version::BREAKING` with ADR-0403, as protocol 0.5's were with ADR-0238.

### Core types (all `#[non_exhaustive]`, `serde` and `schemars` behind features)

```rust
pub struct Locator {
    pub window: Option<WindowId>,
    pub role: Option<Role>,
    pub name: Option<TextMatch>,
    pub value: Option<TextMatch>,
    pub description: Option<TextMatch>,
    pub identifier: Option<String>,          // exact; ADR-0240
    pub state: StateFilter,                  // checked, disabled, focused, expanded, selected: Option<…>
    pub within: Option<Box<Locator>>,        // ancestor scope (Playwright chaining, BiDi startNodes)
    pub has: Option<Box<Locator>>,           // descendant filter (Playwright `has`)
    pub pick: Pick,                          // Strict (default) | First | Last | Nth(u32)
}
pub enum TextMatch { Exact { text: String, ignore_case: bool }, Contains { … }, Prefix { … } }

pub struct ElementRef { pub window: WindowId, pub element: ElementId }   // ElementId is generational
pub enum Target { Element(ElementRef), Locator(Locator), Point { window: WindowId, at: LogicalPoint } }

pub enum InputPath { Semantic, Synthetic, Os }
pub struct InputPolicy { pub prefer: InputPath, pub require: bool }   // Default: Synthetic, not required
pub enum Snapshot { None, Delta, Full }                                // MCP default Delta, Rust default None
pub struct SnapshotDelta { pub from: TreeRevision, pub to: TreeRevision,
                           pub appeared: Vec<Node>, pub gone: Vec<ElementRef>, pub changed: Vec<NodeChange> }

pub struct ActionSequence { pub sources: Vec<InputSource> }   // BiDi performActions shape
pub enum InputSource {
    Pointer { id: String, device: PointerDevice /* mouse|touch|pen */, actions: Vec<PointerAction> },
    Wheel { id: String, actions: Vec<WheelAction> },
    Keys { id: String, actions: Vec<KeyAction> },             // key vocabulary = flui-platform-api's
    Text { text: String },                                    // committed text
    Ime { actions: Vec<ImeAction> },                          // set_composition / commit / cancel
    Trackpad { id: String, actions: Vec<TrackpadAction> },    // pinch, rotate, pan phases
}
// ticks: every source's n-th action shares tick n; PointerAction::Pause/KeyAction::Pause keep alignment

pub enum Effect { Ran, MayHaveRun, Partial { sent: u32, total: u32, unit: Unit }, Incidental }
pub struct ActOutcome { pub via: InputPath, pub effect: Effect, pub observed: Option<JournalSpan>,
                        pub snapshot: Option<SnapshotReading> }   // Delta or Full, as asked
pub struct PerfReport { pub frames: u64, pub frame_time: Distribution, pub dropped: u32, pub janky: u32,
                        pub refresh_period: Option<Duration>, pub input_to_present: Option<Latency>,
                        pub worst: Vec<FrameSample> }              // phase times per worst frame
pub struct AuditFinding { pub rule: AuditRule, pub node: ElementRef, pub detail: String }
pub enum AuditRule { Unnamed, FocusOrder, TargetSize, NoAlternative, AlternativeDiffers }

pub enum Condition {
    Appears(Locator), Gone(Locator), Matches { locator: Locator, expect: Expectation },
    Settled, Frames(u32), Event(EventFilter), All(Vec<Condition>), Any(Vec<Condition>),
}
pub enum Expectation { Name(TextMatch), Value(TextMatch), State(StateFilter), Count(u32), Focused }
pub struct WaitOutcome { pub end: WaitEnd, pub frames: u64, pub observation: Observation,
                         pub unsettled: Vec<UnsettledCause> }   // pending frame, transient callbacks, timers, images
pub struct InspectNode { pub id: InspectHandle, pub kind: String, pub fields: Vec<InspectField>,
                         pub rect: Option<LogicalRect>, pub shown: Option<InspectShown>,
                         pub links: Vec<InspectHandle>,
                         pub omitted_children: u32 }   // in a `Preorder`: one list, each node with its depth
pub struct InspectShown { pub rect: LogicalRect, pub visible: Option<LogicalRect>,
                          pub opacity: f64, pub order: u32 }   // in the window, after its last frame
pub struct InspectReading { pub nodes: Preorder<InspectNode>, pub truncated: bool,
                            pub frame: Option<u64> }   // the last frame in it, as `window.frame` numbers it
pub struct Screenshot { pub source: CaptureSource, pub width: u32, pub height: u32,
                        pub scale: f64, pub frame: Option<u64>,
                        pub region: Option<LogicalRect>, pub blob: BlobRef,
                        pub pixels: Pixels }   // RGBA8 in process; not in the JSON
```

`Node` gains `identifier` (schema 0.5). `Tree` stays ADR-0080's. `outline` stays the agent-facing
snapshot (`- button "Increment" [ref=e12] …`, `ref=e12@7f2m` where a front end shows it, ADR-0502); refs are `ElementRef`s written `w3/e12` when a
session spans windows.

## Inside the app (ADR-0239)

### Execution model

Every agent method is an owner-inbox job run at the next frame boundary, as `SemanticsAgent` does
today (`flui-runtime/src/ui_runtime/agent.rs`). The endpoint thread never touches owner state; it
parses, enqueues, waits a bounded time and answers. Consequences:

- **Consistency.** A locate and an actionability check each read one committed tree
  (`element.locate` answers with the tree revision). The protocol has no `batch` method. On the
  synthetic and semantic paths the agent answers a gesture itself: it checks actionability at each
  frame boundary until the target is attached, visible, stable over two frames, enabled and
  receives the hit, and injects in the turn the check passed, aimed at that frame's bounds
  (ADR-0400 §2). On the `os` path the driver composes `element.tap` from `element.actionability`
  and `os.perform_actions` at the point the facts named; an element that moved between the two is what
  `receives` at the next check catches.
- **Waits do not poll.** `wait.until` registers the condition with the owner. The owner evaluates
  it after each frame's semantics publish and after each input delivery, and answers when it holds or
  at the deadline. Live targets express the deadline in the runtime's `ClockSource`, so a test's
  motion override (`clock.set`) also slows timeouts consistently. Headless waits run on the
  manual clock. The `flui_testing::Headless` connection moves it to each next wake, up to the
  wait's limit of virtual time (ADR-0400 §3), so the outcome is deterministic.
- **Unsettled causes** are one list the host gathers after each turn, the runtime's half and its
  own, each with what clears it; the same list answers `wait.settled` and the host's settle
  (ADR-0400 §3; kittest reports repaint causes; Flutter `waitUntilNoTransientCallbacks`).
- **Reentrancy (F5).** Jobs run outside any borrow of the agent table. The owner commits the job's
  answer slot before running user-visible effects (semantics action handlers, injected input
  dispatch), and a callback that closes the window makes the answer `gone` rather than tearing the
  job. Answers are moved out before the reply is sent.
- **Containment (F4).** A job runs under the runtime's existing panic containment; a panic answers
  `platform` with the first failure, and the next job runs. A panicking condition evaluator drops
  only its own wait.

### Synthetic input

`input.inject` turns an `ActionSequence` into `PlatformInput` and feeds it into the window's
host input path, the same entry native events take (`OwnerHost` dispatch in `flui-app`; the
`HeadlessHost::dispatch` in tests). Recognizers, the held-input lane, input taps and recordings
therefore see it exactly as native input. Ticks map to frame boundaries: one tick's events are
dispatched together; a `pause` spans frames by the clock. Devices are registered with the platform
input vocabulary's device ids under a driver-owned device class, so a recording marks them. The
agent tracks every contact and key it pressed, under the lease it was asked through, and releases
or cancels them when that lease ends (the connection closes or the window does, ADR-0421) or
`input.release_actions` is called (F2, R14).

### Input journal

A bounded ring per window (default 4096 entries) of delivered input, written by an input tap
(ADR-0215 `InputTap`) the agent installs. Each entry holds sequence, device class, kind, logical
position, timestamp and whether the driver injected it. `input.journal{since}` and `input.entry_added` events
read it, and `input.journal` counts every input of each kind the platform ever delivered to the
window and the text it typed there, in UTF-16 code units, the text it writes into a field itself
included. OS-path actions observe through those counts (R13): the driver reads them before the first
event and has the app hold a `wait.until` over `Condition::Input` and `Condition::Typed` until each
has grown by what was sent. All of it is `ran`; less is `may_have_run` with what arrived.
Gesture-arena `Decision` rows from the same tap feed the inspector timeline.

### Trees

- `window.snapshot` / `element.locate`: `flui-semantics::agent` resolves a `Locator` over the
  published `SemanticsOwner` tree. `element.locate` lists every match of a strict locator and
  narrows to the one match `first`, `last` or `nth` names; strictness bites where one element is
  needed (an action, an expectation about one element), which answers `ambiguous`. Matches carry
  the tree revision. `TextMatch` is exact/contains/prefix only, so no regex engine enters the app.
  Both read every built node, rows a scrollable keeps past its viewport included, through
  AccessKit's filter without its clip rule; `visible` says whether one is shown.
All three trees are walked through ADR-0242's `InspectTree` and answer the owned `Inspect`
snapshot, so every property arrives typed:

- `inspect.widget_tree`: the element tree and the lists that build their rows as they scroll into
  view, one tree through `InspectTree`. Each node reports its view kind and the module that declares
  it, key, element kind (`debug_kind`), lifecycle state, the linked render id, the line that made it,
  the line its type is written on, and the fields of `View::inspect` when the view describes itself.
- `inspect.render_tree`: the render tree's `InspectTree` replaces `PipelineOwner::debug_diagnostics_tree`.
  It reports constraints, size, offset, dirty flags and the linked semantics node, with the render
  object's own `Inspect` fields, and where the window shows the object
  (`InspectNode::shown`): its box and the part of it no clip cuts away, its opacity, and its place
  in the paint order, so a client finds what lies under a point of a picture without a round trip.
- `inspect.layer_tree`: the layer tree's `InspectTree`, which `flui_layer::testing::inspect` builds on.

Ids are `InspectId`s with a kind prefix (`v`, `r`, `l`) and the generational slot of the tree's
own ID (`ElementId`, `RenderId`, `LayerId`), so identity follows the "Identity is not a label" rule.

### Actionability facts

`element.actionability{element, point?}` answers the following, all in one frame:

- `attached`;
- `rect` (surface logical);
- `visible`: shown by the filtered tree, non-empty and intersecting the window's visible region
  and every ancestor that clips its children. The semantics assembly narrows a node to the paint
  clips above it and does not publish one clipped out, except content a scrollable keeps past its
  viewport for a reveal: that keeps its bounds, and the node that covers its paint clip publishes
  `clips_children`, AccessKit's form of Flutter's `isHidden`;
- `stable`: rect equal to the previous frame's;
- `enabled`: not `disabled`, no disabled ancestor;
- `receives`: whether the render hit-test at `point` (default: the rect's centre, clamped inside
  the visible part) resolves to a semantics node equal to or under the target. When it does not,
  the answer is `covered_by` (that node's outline).

The hit-test is the caller's: `actionability_point` says where the pointer lands, the agent runs
`PipelineOwner`'s pointer hit-test there and hands the path to `actionability_wire`, so no render
code runs under a semantics borrow. The node reached is found from the first render object of the
path that shows one: a region it authored that the point reaches (a paragraph's link, on its glyph
boxes alone when it wraps, nowhere for a run with no glyphs), else its own node, whose id is the
render object's id, so there is no
separate index to keep in step; a region node names the render object that authored it.
A render object with no node of its own and no region at the point passes the pointer up the
path. The agent polls `stable` across two frames, passing the
earlier bounds, and repeats until the action timeout (Playwright's actionability, XCUI
`isHittable`, Masonry's interactive check).

### Presented-frame capture

`window.screenshot{window, region?}` copies the window's retained image, the working image of the
last presented frame, without drawing a frame, as
[ADR-0472](../../../adr/ADR-0472-a-window-snapshot-is-a-ticketed-copy-of-its-retained-image-answered-once-on-the-owners-thread.md)
decides. A hidden or minimised window answers the same way. Each window has four requests
pending at most; a fifth answers `busy`. A window with no retained image draws one frame that
keeps it and answers then; a map that does not complete answers `timeout`. The headless host
answers `not_supported`. `window.rendered_screenshot` waits on a later record.
The pixels cross the connection as they are, rows of RGBA8 (`image/x-rgba8`); a client that wants a PNG writes it.

### Snapshot delta

Each acting job records the semantics revision it started on. When the action's effect has
settled (the composed method's own wait, or one frame for a bare act), the agent diffs the
published tree against that revision by `ElementId`:

- **appeared**: ids not in the old tree;
- **gone**: ids no longer in the tree;
- **changed**: same id, different name, value, description, state or actions. Bounds-only
  changes are left out unless asked, so a scroll does not flood the delta.

The diff is computed in `flui-semantics::agent` and capped like any read (`truncated`). MCP asks
for `Delta` by default; `Full` is the old outline.

### Performance samples

Between `perf.start` and `perf.stop` the agent keeps, per presented frame, its `FrameSnapshot`
(`flui-scheduler` `frame_telemetry.rs`):

- frame id, segment start and end, submit time, present outcome;
- the `input_epochs` it consumed, joined with the journal so each input gets the frame that first
  consumed it;
- the phase durations from the runtime's frame tracing.

`perf.stop` answers a `PerfReport`:

- frame-time percentiles (p50, p90, p95, p99, max);
- dropped frames: a present deadline missed against the presentation's refresh period, from
  ADR-0236's snapshot (an unknown period answers `None`, and the budget then cannot judge jank and
  says so);
- janky frames: dropped frames whose work also exceeds `jank_multiplier` × the period (default 2,
  JankStats' default), reported in their own count and included in `dropped`;
- input-to-present latency: the input's routing to the platform's showing of the frame that carried it, split into
  input delay (routing to the start of that frame), processing (that frame's build, layout
  and paint) and presentation delay (submit to showing), INP's three phases;
- the worst N frames with their phases and the `perf.tag` states active during them;
- the N views whose own builds took the longest: builds, skips, causes, place of creation and what
  keeps each from being skipped (ADR-0448 §4).

`perf.expect` on a real device runs the span `iterations` times (default 5) and judges the median
of the per-iteration percentiles.

`perf.expect` checks a `PerfBudget` (`max_dropped`, `p95_frame_time`, `p95_input_to_present` in
periods or milliseconds) keyed by target, for example `android:SM-G991B`. A target with no budget
entry is cannot-verify, never pass. Headless reports frame counts and phase work only, since
virtual time has no latency.

### Recording

`recording.start{layers}` installs the ADR-0215 recording tap (input layer) and, where the build
carries `flui-native`'s `native-capture`, the native capture hook (native layer). Rows stream to
the driver as `recording.row` events. `recording.stop` ends the recording with its `End` row. Privacy
follows ADR-0215 §5: text, and the keys that spell it, are redacted unless `keep_text` is set.

### Transports and launch contract

| Target | Endpoint | Credentials and options reach the app through |
|---|---|---|
| Windows | named pipe, current-user SID, remote refused (existing) | env `FLUI_AGENT_ENDPOINT`, `FLUI_AGENT_TOKEN` |
| macOS, Linux | Unix socket in a `0700` directory (existing) | env |
| iOS Simulator | Unix socket on the host filesystem (the simulator shares it) | `SIMCTL_CHILD_FLUI_AGENT_*` env on `simctl launch` |
| Android | abstract Unix socket `@flui-agent-<random>` (`interprocess` namespaced name); host side `adb forward tcp:0 localabstract:…` bound to 127.0.0.1 | intent extras `flui.agent.endpoint`, `flui.agent.token` on `am start`, read by the Android runner through the Java view (ADR-0237) |
| Chrome | BiDi: the driver adds a preload script that installs the launch object (the export's name as the endpoint, and the token) before the wasm starts. The web runner exports `__flui_agent` as `{ version, connect(onLine) }`; the driver connects with a BiDi channel as `onLine`, so each line comes back as a `script.message`, and sends each line with `send` on the connection `connect` answered (`script.callFunction`) | the preload script; no URL parameter carries the token |
| Headless | none: `flui_testing::Headless` calls the runtime's agent in-process; `flui-driver` has no headless lane (ADR-0400 §1) | — |

`FLUI_AGENT_EXIT_ON_DISCONNECT=1` (env or extra) makes a launched app exit when its driver's
connection closes. Together with OS-level ownership (a Windows job object with kill-on-close,
a process group ended by a keeper on Unix, `am force-stop`, `simctl terminate`), this
ends a launched app when the driver dies (F2). An attached app never gets the flag.

**Builds.** The agent compiles under `cfg(any(debug_assertions, feature = "driver"))` in
`flui-app`; the facade's `driver` feature forwards to it. When the environment carries no
endpoint, the agent attaches nothing: no thread, no socket and no tap (R3). Release builds without
the feature contain none of the code.

## The client (`flui-driver`)

### API

A Rust test is a `flui_testing::Tester` over a connection (ADR-0400 §1). `flui-driver` supplies
the connection to a running app, `Device`:

```rust
use flui_driver::{Device, Launch};
use flui_testing::{Tester, find, value};

fn increments<C: Connection>(t: &mut Tester<C>) {
    t.tap(&find::button("Increment"));               // the session's policy picks the path
    t.expect(&find::id("counter"), value("1"));
}
flui::testing::scenarios! { root: counter, window: WindowSpec::phone(), [increments] }  // headless tests, and `each`

// a crate's `device` target: the same functions against a launched app, through `each`
let mut t = Tester::attach(Device::launch(Launch::executable(exe))?, spec);  // or Launch::cargo_example
increments(&mut t);
```

The headless `#[test]` that `scenarios!` makes mounts its root with `Tester::mount_in` over
`flui_testing::Headless`; `flui-driver` is not involved. Captures and baselines (`screenshot`,
`expect_baseline`) join with the pixels task (FD10). The handle-chaining front end this spec first
described (`Driver`, `Window`, `Element`, `ElementLocator`, `expect`, `expect_soft`,
`Launch::headless`) is replaced by this shape, and task TP18 of
[the testing-platform spec](../testing-platform/tasks.md) deletes it.

- `Device` owns one launched target, its lanes and its connection, and implements
  `flui_protocol::client::Connection`. It is `Send` but not `Sync`; front ends wrap it in a worker
  when they need concurrency. Methods are synchronous. Lanes that need a thread affinity (UIA's
  COM apartment, AppKit's main thread) run on a lane worker thread the target owns, as
  desktop-mcp's `worker.rs` does today. A queued job is cancellable by one compare-and-swap.
- `Tester` holds the scenario's verbs; `Device` holds the method table. A finder is a
  `flui_testing::Find` over the protocol's `Locator`, resolved again at each use, and an action
  takes a `Find<One>`, so a locator that matches two elements is `TestError::Ambiguous` with every
  candidate. The options of a gesture are set on the verb (an input path, `.require(..)`,
  `.force()`, `.timeout(..)`, `.snapshot(..)`); the methods the table gives a real target alone
  (`perform_via(InputPath::Os)`, `os_tree`, `release_input`) are inherent methods of
  `Tester<Device>`.
- `Tester::expect(&find, matcher)` is one `wait.until` whose condition the matcher lowers to
  (`exists`, `gone`, `count`, `name`, `value`, `checked`, `enabled`, `focused`, …), with a 5 s
  default and never a client-side poll loop. `Tester::checks` collects soft failures into the
  `Tester`'s report.
- `Tester::attach(device, spec)` takes a `WindowSpec` (size, platform convention, scale, safe
  area). It checks the window's placement against it and refuses another with
  `TestError::WindowMismatch`: a scenario fixes its window (F9). `Tester::try_attach` returns the
  error, and a spec that names no platform convention is met by a window of any.
- `Launch` describes the target and artifact (exe, `.app`, `.apk`, wasm bundle). It has no headless
  view factory: a headless run is `Tester::mount`. Building is not the driver's business:
  `flui drive launch` and the xtask scenarios use `flui-cli`'s per-target build pipeline.
  `Launch::cargo_example` covers host-desktop tests.
- Errors: `flui_driver::Error`, a `thiserror` enum with a variant per ADR-0080/0238 code carrying
  its fields (`Ambiguous { candidates }`, `NotActionable { failed, covered_by }`, `Gone { kind }`,
  `NotSupported { capability }`…), plus `Io`, `Protocol` and `Lane`. `retry()`, `effect()` and
  `is_cannot_verify()` come from the code. The report's verdict rule reads `is_cannot_verify`.
  `Tester` reports them as `TestError` with a `Diagnosis` (ADR-0400 §2).

### Connections

`Device` implements the public `flui_protocol::client::Connection` (ADR-0400 §1), the one trait
`flui_testing::Tester` is generic over:

```rust
pub trait Connection {
    fn call<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError>;
    fn wait(&mut self, condition: &Condition, limit: Duration) -> Result<WaitOutcome, CallError>;
    fn perform(&mut self, actions: &ActionSequence) -> Result<Performed, CallError>;
    fn now(&self) -> ClockReading;
}
```

Below it `Device` has two transports: `SocketConnection` (NDJSON plus blob frames over
`interprocess`, or over the `adb`-forwarded TCP loopback) and `BidiConnection`
(`script.callFunction` and `script.message`, with the Chrome lane). A `Device` has a real clock, so
it is not a `VirtualClock`. There is no `headless` feature and no in-process lane in
`flui-driver`: `flui_testing::Headless` and `flui_app::testing::AppRun` implement the same trait
over the agent's own conversation (`flui_runtime::agent::Session`, which `flui-runtime` admits to
the hosts only) and count a wait in the host's virtual time. The transports are private to the
crate; a front end sees `Device`.

### Coordinates (F9)

The agent answers surface-logical rects plus `window.placement`: the surface's logical size and
scale, and whether it is shown and focused. Where the surface sits on screen is the lane's to say
(`Lane::locate_window`, which reads the placement's `position` where an app reports one); a lane
that knows its monitors' device-pixel origins (mixed-DPI desktops) adds them to the geometry when it
lands. The OS path maps each point with checked arithmetic in `f64`, refuses non-finite results and
refuses a point outside the window's surface as `outside_target`. Points are never clamped into
it. Whether the point is shown (not clipped by an ancestor, not covered) is the actionability
check's, which the app answers before the point is chosen; the mapping checks the surface's
bounds. Mapping and refusal sit in one pure module with a table test over extreme scales (0.5 to
8), negative origins, fractional boundaries and RTL (an RTL window's points are already
physical-left based, so mapping is direction-free; a test pins that, and another drives an OS tap
on an RTL row's first button through a scripted lane).

### OS input on a shared desktop

OS input is never the default (`InputPolicy::default()` is `Synthetic`). It runs only when the
session asks for it (`InputPolicy { prefer: Os, .. }`, `--via os`, or a scenario marked
`certification`). Three guards protect the person at the machine:

1. **Announcement.** Before the first OS event, the driver prints one line, for example "OS input:
   will take mouse and keyboard on this desktop for about 40 s; move the mouse to abort", to
   stderr and into the report and trace. A scenario declares its devices and estimated duration;
   an ad-hoc CLI call announces its own single action. On an interactive terminal on a shared
   desktop, `flui drive` also waits a 3 s grace period, which `--yes` skips.
2. **User-activity abort.** Each desktop lane watches for input it did not inject:
   - Windows: `WH_MOUSE_LL` / `WH_KEYBOARD_LL` hooks on a guard thread; an event is the lane's
     only when it carries `LLMHF_INJECTED`/`LLKHF_INJECTED` and the lane's tag in its extra
     information, so another program's injected input ends a run too. Touch and pen come as raw
     input from the digitizers, which a device sends and the lane's synthetic device does not. A
     hook procedure posts what it saw to its own thread's queue, so no trampoline holds the state;
   - macOS: a listen-only session `CGEventTap`; an event is the lane's only with the private source
     state, the lane's tag as its user data and the driver's `kCGEventSourceUnixProcessID`, and a
     tap the system turned off ends the run;
   - X11: XInput2 raw events from devices other than the XTEST virtual devices, and from them
     past the count of events the lane faked (another program's XTEST input);
   - Wayland: none available, so OS input there requires an isolated session;
   - Android: on a physical device, `getevent -l` (on a terminal, so each line comes as printed)
     on input devices other than the lane's `uinput` devices (`adb shell input` events come from
     no device node and are told apart by that); a key press or release, a multi-touch axis or a
     relative motion counts, a sensor's axes and a switch do not; an emulator is isolated. A
     device is admitted only guarded, as the shared desktop is (`os_input::admit`);
   - iOS Simulator and Chrome headless: isolated, no guard needed.

   The first foreign event makes the run stop, in the middle of a pause too, `release_all`, and end the
   run *cannot verify* with `interrupted_by_user` (F11). A lane with no guard on a shared desktop
   refuses OS input with `not_supported{capability: "user_activity_guard"}` and names the
   isolation mode to use.
3. **Isolation modes.** `Isolation` (`flui_protocol::session`) is part of the session and the
   report:

| Platform | Isolation mode | How the driver uses it |
|---|---|---|
| Windows | three candidates, each gated by a spike (its procedure and go/no-go criteria in tasks.md, FD11) that shows injected input stays out of the host session and GPU presentation works: Windows Sandbox (`.wsb` with the build mapped read-only, the driver launched inside); a second user session; a loopback RDP session to the same machine (the separate-desktop approach UFO² documents). Until a spike passes, the lane refuses its mode (`not_supported` naming `windows_isolation_<mode>`) | the driver runs inside and writes its report and trace to a mapped or shared folder; a candidate that fails its spike is removed from the spec |
| Linux | Xvfb (CI default) or a separate seat; for Wayland a headless or nested compositor (weston, cage) | `DISPLAY` / `WAYLAND_DISPLAY` set for the launched app and the lane only |
| macOS | a second user session (fast user switching) or a VM | the run happens in that session; the host session is untouched |
| Android | an emulator (`emulator -no-window`) when hardware fidelity is not the point | the target picks the AVD; a physical device is chosen explicitly |
| iOS | the Simulator | always isolated |
| Chrome | headless | always isolated |

`shared` is the mode of an ordinary desktop. It is allowed only with the announcement and the
guard.

### Lanes

```rust
pub trait Lane: Send {
    fn name(&self) -> &str;
    fn capabilities(&self) -> LaneCapabilities;      // pointers, keys, isolation, guarded, fidelity
    fn guard(&mut self) -> Option<&mut dyn ActivityGuard>;
    fn locate_window(&mut self, placement: &Placement) -> Result<WindowGeometry>;
    fn check(&mut self, events: &[OsEvent]) -> Result<()>; // before the first event; accepts by default
    fn send(&mut self, event: &OsEvent) -> Result<()>; // one event: a single-step move, a press, a pause
    fn release_all(&mut self) -> Result<()>;
    fn read_tree(&mut self, placement: &Placement, app: &Tree) -> Result<Tree>; // not_supported by default
    fn invoke(&mut self, placement: &Placement, identifier: &str, app: &Tree) -> Result<()>; // not_supported by default
    fn capture_window(&mut self, placement: &Placement) -> Result<pixels::Image>; // not_supported by default
}
```

The driver turns an action sequence into `OsEvent`s (`steps::os_events`) and sends them through
`lane::send_guarded`, which asks `check` once, then the guard before every event, and releases on
every exit, so the user-activity rule is held once, at the seam. The OS tree (`read_tree`, the
projection `os.compare_projection` compares) and activation through the accessibility API
(`invoke`) came with the Windows lane, and so did its capture (`capture_window`), which FD10 makes
the `os` source; launching through a lane joins with the device lanes. A trait object,
because the lane is chosen at run time from the target. Each lane is a module
behind `cfg(target_os)` or a cargo feature (`android`, `ios-sim`, `chrome`, `wayland`; the host
desktop lane is default). An operation the lane lacks is `not_supported` naming it, before any
event is sent.

| Lane | Real input | OS accessibility read | OS capture | Process |
|---|---|---|---|---|
| windows | `SendInput` (mouse, keys, `VK_PACKET` text); `InjectSyntheticPointerInput` (touch, pen); TSF IME through the target's text store is out of the lane's reach, so IME uses `input.inject`. The safety checks are ported from desktop-mcp (`input/{mod,device}.rs`): the input desktop, foreground, window under each point, physical state, shell hotkeys and Sticky Keys, held-input recovery | UIA through the `windows` crate, the role table from `tools/xtask/src/device/uia_role_table.rs` (`lane::windows::roles`) | Windows Graphics Capture through the `windows` crate, window-scoped | `CreateProcess` in a kill-on-close job |
| macos | `CGEventPost` into the session (mouse, scroll in points, the repeats of a held key and the release after them) and `CGEventPostToPid` (every other key event) from a private, tagged event source via `objc2-core-graphics`; a pen is refused while the AppKit host reads tablet events as the mouse | AX via `objc2-application-services` (`AXUIElement`), replacing `macos-ax-client.swift` | ScreenCaptureKit window capture from macOS 14, the framework loaded by name through the Objective-C runtime since FLUI runs on releases without it, replacing `screencapture -l` | a process group led by the driver's keeper (`launch::tree`, on every Unix host), killed whole with the session and with the driver's process |
| x11 | XTEST (`x11rb`): keys by the server's keymap, a character on no key through a spare key mapped for the text; touch and pen refused | AT-SPI (`atspi`), the role table `lane::atspi::roles` | `GetImage` on the window | same as macos |
| wayland | libei (`reis`) from a compositor's EIS socket or the RemoteDesktop portal (asked over zbus); keys and text through EI's text interface; portal refusal is cannot-verify | AT-SPI | none: the ScreenCast portal's PipeWire stream needs a C library no Linux build links (`docs/gaps.md`) | same as macos |
| android | `adb shell input`: a contact held between events through `motionevent` on the touch screen or the mouse (primary button only), keys sent at their release as `keyevent` or `keycombination`, printable ASCII as `input text`, a scroll as `input mouse scroll` in detents; one pointer and no hover, so a second contact is refused. A pen goes through a `uinput` device the lane registers and syncs with (`uinput -` reading JSON lines). `uinput` without root works only on some devices, so it is a probed capability (`uinput_device`): the probe registers, syncs and removes a test device once per session, and the pen answers `not_supported` where it fails; a touchpad's gesture goes through no OS lane (`steps::os_events` refuses it). Which `input` commands exist is read from the device's usage. The app's window (the focused window's frame, by its hash, on the default display) and the display's rotation come from `dumpsys window`, which pauses no accessibility service | `uiautomator dump`, matched to the app's own tree by structure, role (the class table `lane::android::roles`), content description, toggled state where the app's read reports it, enabled state and bounds, since `accesskit_android` sets no `viewIdResourceName`; the tree is read only while no accessibility service runs, on a device or an emulator, since the dump suspends every service; no activation, since UI Automator performs no action (recorded in `docs/gaps.md`) | `exec-out screencap` raw, cut to the window; a pixel format other than RGBA or RGBX is captured again with `-p` and decoded | `adb install`, `am start -W` with extras, `adb forward tcp:0 localabstract:…`, `am force-stop` and the forward removed when the lane ends |
| ios_simulator | none (D23): every input event is refused as `not_supported` naming `ios_simulator_hid`, with the Xcode and runtime, before anything is sent, until a supported channel exists | AX via `objc2-application-services` on the Simulator's window (Simulator.app, DeviceHub from Xcode 27), which bridges the iOS app's elements under a group that is the device's screen; the window found by its title among the windows on screen and taken by an allow-list every host goes through (the one naming the device's UDID, whatever the others name; else the one naming no UUID, only while no other listed simulator shares the title; any other UUID never; two naming the UDID, or two naming none, refused), the screen among every group within ten levels (an `iOSContentGroup` first, else the shallowest of the app's window's shape), each element's frame placed on the window by the screen's scale, and the elements matched to the app's own tree by role (the trait table `lane::ios_simulator::roles`), label, state and bounds, an ambiguity refused; activation through `AXPress`; the client shared with the macOS lane (`lane::ax`) | `simctl io <udid> screenshot`, its file length and declared size checked against the window before decoding | `simctl install`, `simctl launch --terminate-running-process` with the endpoint and token as `SIMCTL_CHILD_` launch values, `simctl terminate` when the lane ends |
| chrome | BiDi `input.performActions` (trusted input: mouse, pen, touch, wheel, keys), one command of one instant action an event; IME through `goog:cdp.sendCommand` `Input.imeSetComposition`/`insertText`, the one lane that composes | none yet: the canvas mirrors its tree as an ARIA DOM, which the lane does not read; Chrome's accessibility tree over it (`Accessibility.getFullAXTree` through `goog:cdp`) is where it would | `browsingContext.captureScreenshot` clipped to the canvas | ChromeDriver from `CHROMEDRIVER` (or `CHROMEWEBDRIVER`'s directory) or a cached copy whose SHA-256 matches its record, fetched from Chrome for Testing only when the launch allows it; Chrome always headless; the page served by a loopback server of the lane's own |

### Determinism of OS lanes

Three rules come from what the interaction work measured.

- **Fixed window size.** A scenario declares its window (logical size, scale factor). The driver
  sets it at launch and refuses to run (`invalid_argument`, naming expected and actual) when the
  OS gives another, because HTML drops landed at 800×600 but not at 640×480.
- **Single-step moves.** A lane sends every `pointerMove` as one step to its destination,
  separated from the next action by an explicit `pause`. A gesture's path is a sequence of such
  steps generated by the driver, never a single multi-step move left to the OS or browser to
  interpolate. Chrome interpolates multi-step BiDi moves, which made recordings vary between runs.
- **Replay fidelity per lane.** `LaneCapabilities::fidelity` says what a lane reproduces exactly.
  It is recorded in the trace header (ADR-0241) and decides what replay and golden holds compare:

| Lane | Positions | Event order and kinds | Timing |
|---|---|---|---|
| windows | exact (device pixels) | exact | not compared |
| macos | exact (points) | exact | not compared |
| x11 | exact | exact | not compared |
| wayland | exact once measured; order-only until then | exact | not compared |
| chrome | exact with single-step moves | exact | not compared |
| android | order-only (the platform resamples moves) | exact | not compared |
| ios_simulator | order-only (it sends no input) | none sent | not compared |
| synthetic, headless | exact | exact | exact on the virtual clock |

A lane's row changes only with a measurement on that platform, recorded in the lane's module docs.

The iOS Simulator lane sends no OS input (D23, the session lead's change of 2026-11-20 to the
owner's D5): each input is refused as `not_supported` naming `ios_simulator_hid` until a
supported channel exists, and the choice of that channel is the owner's. D23 states the evidence and its scope: from Xcode 27 the Simulator drops Indigo HID
buttons and keys and loses touch, DTUHID being `idb`'s default there; before Xcode 27 Indigo is
`idb`'s default with no loss recorded, and the lane refuses there as well, since the rule is no
private channel rather than a split by Xcode version.

### Pixels

`pixels` compares RGBA8 images (`png` for the codec, the one `image` already brings in):

- **Stable capture.** Capture, then capture the next presented frame, until two consecutive
  captures, masked, are equal or the timeout passes (`toHaveScreenshot`).
- **Masks.** Each mask locator's rect is painted a fixed colour in both images before comparing.
- **Metric.** Per-pixel YIQ ΔE (the pixelmatch metric Playwright and kittest use), default
  threshold 0.1, plus `max_diff_pixels` (default 0) or `max_diff_ratio`. Anti-aliased pixels are
  not excused by default. This departs deliberately from Chromatic, which ignores anti-aliasing
  unless asked: FLUI's own rasterizer is the thing under test, and its anti-aliasing is part of what
  a baseline pins. `ignore_antialiasing` is an opt-in for app-level screens. Each comparison
  records the adapter, backend, font set and scale factor beside its result.
- **Baselines.** `<baseline dir>/<name>/<source>-<backend>-<os>.png`, source and backend from
  the capture (`presented-win32`, `rendered-headless`, `os-windows`, …), under the directory the
  caller names. A missing baseline fails and writes `.new.png`; a mismatch writes `.new.png` and
  `.diff.png`. `FLUI_DRIVER_UPDATE_BASELINES=none|missing|changed|all` writes them, is refused
  when `CI` is set, and a check that wrote a baseline still fails.
- **Predicates.** On a capture: `expect_color_at(point, rgba, tolerance)`,
  `expect_differs_from(&capture, region)`, `expect_same_as(&capture, region)`,
  `expect_uniform(region, tolerance)`; on a window, `expect_stable_for(frames)`.
- Fonts: captures come from apps on bundled fonts (`FontCollection::new()`), which
  `docs/testing.md` already requires of tests. A baseline is recorded per backend because GPU
  rasterization differs (kittest documents the sources: MSAA, filtering, float rounding).

### Trace (ADR-0241)

A trace is a directory `<name>.flui-trace/`:

- `trace.jsonl`: a header, then rows;
- `input.jsonl`: an ADR-0215 recording, verbatim;
- `native/<n>.jsonl`: one native recording per stream the backend journals, in the protocol's
  native recording format (`flui_protocol::native_recording`), with `native/index.json`;
- `evidence/<sha256>.<png|json>`: content-addressed, so a repeated tree snapshot costs nothing.

```text
{"flui_trace":2,"protocol":"0.5","target":{"kind":"windows","backend":"win32","app":"interaction_gallery","profile":"debug"},"started_unix_ms":…,"privacy":"redact"}
{"command":{"seq":1,"t_ms":0,"method":"element.tap","params":{"target":{"locator":{…}},"via":"os"}}}
{"result":{"seq":1,"t_ms":41,"ok":{"via":"os","effect":"ran","observed":{…}},"evidence":["evidence/9f…json"]}}
{"event":{"t_ms":42,"name":"window.frame","params":{"frame":118}}}
{"gap":{"rows":3,"reason":"evidence_lost"}}
{"end":{}}
```

Commands carry locators as the caller wrote them, never only the resolved handle, so a replay
re-resolves (Playwright traces keep the locator). Evidence has a size budget per trace (default
256 MiB). Over budget, it writes a `gap` row and keeps going. A trace is complete only when it ends
with `end`, and a crash leaves an incomplete trace that readers report as such (ADR-0215's rule).
Modes: `off`, `on`, `retain_on_failure` (written in place, removed when the report passes; a
`cannot_verify` run keeps it).

Text is redacted unless `keep_text` is set, and the captures that show it are left out and counted
(`withheld`) unless `keep_captures` keeps them alone (ADR-0241 §4).

- `trace::replay(trace, target)` re-issues the commands and compares each result with the recorded
  one modulo volatile fields: times and frame ids. The names a run mints (handles, the numbers of
  recordings and subscriptions) are paired by first appearance. It answers a divergence report
  (first divergent seq, expected against actual); captures and events are not compared
  (ADR-0241 §6).
- `trace::codegen(trace)` emits a Rust test using the API above: locators become `Locator`
  builders, an element named by handle becomes the locator the trace holds beside it (ADR-0497),
  checks become assertions, and what cannot be written, a capture among it, is a marked
  comment (ADR-0241 §7).

### Accessibility audit

`audit.accessibility` runs in the agent over the published tree in one frame. Its rules are pure
functions in `flui-semantics::audit`:

- **unnamed:** an interactive role or a node with actions has no name and no labelled-by;
- **focus order:** traversal by the focus manager's order visits every focusable node once and
  follows reading order for the window's text direction, so a reversed pair in LTR or RTL is a
  finding;
- **target size:** an interactive node's hit area, its bounds grown to `GestureSettings::min_target`
  as the recognizers do, is below the minimum;
- **no alternative:** a node whose gesture recognizers (from the arena's registry) offer an
  interaction that no semantics action and no keyboard binding reaches.

`flui-testing`'s `assert_gesture_alternatives` and its minimum-target checks move onto these
functions, so the headless assertion and the driver share one implementation.
`audit.alternatives` is the dynamic half, composed in the driver. For each gesture-only
interaction it performs the gesture, records the snapshot delta, resets (relaunches or replays to
the start state), performs the alternative, and compares the deltas. When they differ, the finding
is `AlternativeDiffers`. The standard scenario `a11y-audit` runs both over every window of an app.

### Layout and design checks

The failure mode is common among design agents: they build a screen, take a screenshot, and judge
it with a vision model. The model does not notice a label 6 px off centre or two edges 2 px apart,
so the agent reports success. FLUI does not have to guess: the render tree knows every box, and
the text layout knows every line's ink bounds and baseline (`flui-painting` paragraph
`ink_bounds`, line metrics, `did_exceed_max_lines`). The driver checks facts and uses images only
as evidence.

**Facts the agent serves** (`layout.facts{nodes | locator}`, A). For each node, in one frame:

- the render box in window-logical coordinates, after transforms;
- the clip rect that applies;
- for text: ink bounds, line boxes, first and last baselines, the resolved `TextStyle`,
  `TextAlign`, whether it was ellipsized or exceeded its lines, and its painted colour;
- the composited background colour beneath the text, from the scene's paints. When they do not
  determine it (an image or gradient behind, an effect over it), the text is not checked and the
  report lists it under `not_checked` (ADR-0400 §5);
- the parent's layout kind (row, column, stack, overlay, wrap) and alignment;
- the nearest semantics node and identifier.

These come from a new `inspect` query on `flui-rendering` (box, clip, transform), and from
`RenderParagraph`'s layout, exposed as data rather than diagnostics text.

**Assertions** (`layout.expect`, D) are methods of the CLI and MCP `layout` group, and a `Tester`
reads the same facts through `Tester::rect` and the layout reads of ADR-0400 §5. Each assertion
below is one `layout.expect` check:

- the label's ink bounds are centred in the button's content box on both axes;
- the name and email fields are aligned at the leading edge;
- the title's contrast is at least 4.5;
- the row's children have equal gaps;
- the price is not truncated.

The default tolerance is 0.5 logical px. A failure says what was measured: "ink centre (164.0,
22.5) vs container centre (158.0, 22.0): 6.0 px right, 0.5 px down".

**Lint** (`audit.layout`, A). The rules live in `flui-rendering::audit` (geometry) and
`flui-semantics::audit` (roles), as pure functions over facts:

| Rule | Fires when | Default threshold |
|---|---|---|
| `off_centre` | text whose `TextAlign` or parent alignment is centre has ink centre ≠ container content centre | > 0.5 px |
| `near_miss_alignment` | sibling leading or trailing edges, centres or baselines differ but by little | tolerance (0.5 px, shared with assertions) < Δ ≤ 4 px |
| `uneven_gap` | in a row, column or wrap, one gap differs from the others while the rest are equal | > 0.5 px |
| `overlap` | sibling boxes intersect outside a stack, overlay or explicit z-order | area > 1 px² |
| `clipped_text` / `truncated_text` | ink bounds exceed the clip, or the paragraph ellipsized or exceeded `max_lines` unexpectedly | any |
| `outside_window` / `outside_safe_area` | content past the window or the safe-area insets | > 0 px |
| `low_contrast` | WCAG 2.2 relative-luminance contrast below 4.5, or 3 for large text: ≥ 24 logical px, or ≥ 18.66 logical px bold (18 pt and 14 pt, a logical px taken as a CSS px). Disabled controls are skipped and listed in `not_checked` | ratio, compared exactly: the colours come from the scene, not from sampled pixels |
| `non_text_contrast` (optional) | control boundary or focus indicator below 3:1 against its surroundings (WCAG 1.4.11) | ratio |
| `small_target` | shared with the accessibility audit: per-platform minimum (Android 48 dp, iOS 44 pt, desktop and web 24 CSS px per WCAG 2.5.8, or a stricter 44 px profile) with the ATF exemptions (scrollable edge, larger clickable ancestor, clipped by ancestor, inline link) | per platform |
| `hit_region` | the hit region is smaller than the visible bounds | > 0.5 px |
| `duplicate_bounds` / `duplicate_name` | sibling interactive nodes share bounds, or share a name with no distinguishing description | any |

The thresholds are configurable per app (`flui-driver.toml` or the session). A waiver names an
identifier, a rule and a reason. It is recorded in the report, so a waived finding is still visible
and never silent.

Every finding has an outcome:

| Outcome | When | Effect on the verdict |
|---|---|---|
| `error` | a fact breaks a rule | fails a check that asked for the rule |
| `warning` | a rule configured as a warning | never fails |
| `needs_review` | the fact is judgement-dependent: a near-miss pair in a wrap that reflows | keeps the check from `pass`; at best `cannot_verify` until reviewed or waived |
| `suppressed` | waived by identifier and rule | never fails; listed with the waiver's reason |

These follow ATF's result types (ERROR, WARNING, NOT_RUN, SUPPRESSED) and axe's "incomplete".

**Text scale** (`audit.text_scale`, D). The driver sets the app's text scale through the
system-preferences override (`HeadlessHost::set_system_preferences` headless; the agent's
`preferences` override live). It lays the window out at each scale of a list (default 1.0, 1.5,
2.0 and the platform's largest accessibility size), runs the `clipped_text`, `truncated_text`,
`overlap` and `outside_window` rules at each, and restores the scale. Findings carry the scale at
which they first appear.

**Benchmark.** The planted-defect fixtures (each defect with its corrected twin) live in
`crates/flui-driver/benches/layout_defects/`, and `cargo xtask layout-benchmark` runs the lint over
them. Its README reports the lint's results and, as a measured contrast, the same set judged by a
screenshot-only vision check. That turns the claim that vision misses these defects into a number.

**Layout snapshot** (`layout.snapshot`, A; `layout.expect_snapshot`, D). It holds a JSON document
per window. For each identified node (and for role and name keyed nodes):

- rect, ink bounds, baseline;
- font family, size and weight;
- text colour and background colour, and whether the text was truncated.

Comparison uses geometric tolerances (default 0.5 px, colours by ΔE) and reports a numeric diff
per node. Baselines live beside pixel baselines (`<name>/<backend>-<os>.layout.json`); updates
follow the same explicit-update rule. This is the golden for design work: it survives the 1 px
glyph shifts that sank the pixel suite, and its diff says what moved.

**Annotated capture** (`layout.annotated_screenshot`, D, `vision` and `layout` groups). It draws over a
presented or rendered capture: boxes, centre lines, baselines, gap measurements, and each
finding's rule and numbers, coloured by severity. It is meant for a person or a vision model to
look at. Findings never come from looking at it.

**Claim discipline.** `audit.screen` (core in MCP as `audit_screen`) runs `audit.layout` and
`audit.accessibility` on a window. It answers the findings, an annotated capture's blob reference, and the
lists of `checked` and `not_checked` rules with reasons. `Report` carries the same two lists for
every check in a scenario. The verdict rule adds one clause: a check that was requested but did not
run makes the verdict at best `cannot_verify`, never `pass`. A design-agent workflow on FLUI is
then: build the screen, `wait_until` settled, `audit_screen`, fix the findings,
`layout_expect_snapshot` to pin the result. The agent can only claim success with an
`audit_screen` that has no unwaived findings.

### Parity coverage

Each scenario declares the parity rows it proves (`proves = ["pointer.touch", "ime.composition",
…]`), using the row keys of `docs/platform-parity.md`. Then:

- `flui drive report --parity` turns a passing report into the cells to update (environment, row,
  ✅, scenario, date, host);
- `cargo xtask parity` (a new gate in `checks`) parses the matrix and fails when a ✅ cell cites
  no scenario run, or cites a scenario that does not exist or does not declare that row. It also
  lists drivable rows with no scenario, as a warning until FD19 closes them and an error after;
- each `docs/gaps.md` entry names its closing scenario.

A green parity table is then a set of reports, not a set of claims.

### Exploration

`flui_driver::Explore` (built, FD22) starts an app, takes steps in it that nobody wrote until something
that must hold does not, and answers the shortest list of steps found that fails the same way. It is
composed from public methods, so it works on every target:

- **the next step** is one the screen offers, drawn by `Mix`'s weights: tap, double tap, long press,
  swipe, drag to another element, text into a text field, a key chord. What a step reached
  (`app.trail`) decides what is tried first and when to start the app again, and the way back to a
  screen, or to a state of one, with something left to try is the one that led there;
- **the input path** is the session's (synthetic by default);
- **what must hold** after each step:
  - the app runs, answers, and contained no failure;
  - no input is left held;
  - the tree names each element once (that parents and children agree is the shape it is sent in);
  - the control a step is aimed at takes the press it offers, unless something covers it. The others of the
    screen are looked at when a step is aimed at them, and all at once by the screen audit;
  - the conditions the test names, of a screen (`Explore::holds`) or of how the app changes in a run
    (`Explore::holds_throughout`);
- **shortening** first sees the list fail again, then takes runs of steps out while it still fails in a
  fresh start, and makes the steps that are left plainer, within a budget of runs. A step names its
  element by a locator, never by a point. The answer says how often the short list failed when it was
  run again;
- **what is kept** is the steps, as data or as a Rust test (`Found::to_test`). The seed repeats a search
  only on an unchanged app;
- leaving the app is excluded by `Explore::stay_within`, and an element that must not be touched by
  `Explore::avoid`, which holds before every step, those that shorten or replay a failure included.

`flui drive explore` runs it over a project's application, and a run with an agent serves it as `app.explore`.

### Reports (R34)

```rust
pub struct Report { pub verdict: Verdict, pub checks: Vec<Check>, pub trace: Option<PathBuf>,
                    pub cannot_verify: Vec<Capability> }
pub enum Verdict { Pass, Fail, CannotVerify }
```

The verdict is `Fail` if any check failed, else `CannotVerify` if any requested check could not
run or nothing was checked, else `Pass`. The report lists `checked` and `not_checked` (with reasons) for every check, so
a pass always says what it covered. `Report::exit_code()` maps them to 0, 1 and 2. A report prints the same way everywhere: a
human block plus one final line `FLUI_DRIVER_VERDICT=<pass|fail|cannot_verify>`, or `--json`. A
device scenario is `fn(&mut Device, &mut Report) -> Result<()>`. An `Error` that `is_cannot_verify`
becomes a cannot-verify check, never a failure.

## Front ends

- **Rust:** `flui_testing::Tester` (re-exported as `flui::testing`) over `flui_driver::Device` for a
  real target, and over `flui_testing::Headless` for a headless run. A crate's `device` test target
  takes `flui-driver` as a dev-dependency; the facade has no `device` feature and re-exports
  nothing of the driver.
- **CLI:** `flui drive <group> <member>`, mirroring the method table with `_` spelled `-`
  (`flui drive element locate --role button --name Increment`, `flui drive element tap …`,
  `flui drive window screenshot -o shot.png`, `flui drive wait until --appears …`). Every method
  is also reachable as `flui drive call <method> --params <json>`, which keeps R28 true by
  construction, with ergonomic flags on top. A coverage test checks each method has its typed
  subcommand. `flui drive launch` writes `.flui/drive/session.json` (endpoint, token file path,
  target, pid). The token itself lives in a `0600` file beside it, never in the JSON or argv.
  Later commands read it (R30). Output follows flui-cli's policy (`--json`, `--quiet`,
  documented exit codes 0/1/2 for checks).
- **MCP:** `flui mcp` runs the `flui-driver` `mcp` adapter over stdio, at MCP 2026-07-28 and the
  handshake revisions before it (ADR-0421 §10).
  Each method in `METHODS` has a `tier`: `Core`, or one of the capability groups. Tools are
  listed in `METHODS` order, each named for its method (`group_member`, ADR-0403 §7), with its input
  schema from `schemars` and annotations from `EFFECT`. One whose answer holds elements writes them as
  lines within a budget; any other has an output schema and structured content (ADR-0486).
  - **Core (listed by default):** `window_log`, `window_list`, `window_snapshot`, `element_locate`,
    `element_perform_action`, `element_tap`, `element_type_text`, `element_press_keys`,
    `element_scroll_into_view`, `wait_until`, `window_screenshot`, and `session_close` and
    `audit_screen` once the driver composes them (`docs/gaps.md`). Acting tools answer a snapshot
    delta by default.
  - **Groups (`--caps a,b`):** `control` (`app_launch`, `session_attach`, `session_capabilities`,
    `app_reload`, `window_placement`, `wait_frames`, `wait_settled`, `clock_set`,
    `overlay_show_build_status`, `app_build`, `app_config`, `window_environment`), `input`
    (`input_perform_actions`, `input_inject`, `os_perform_actions`, the
    other gestures), `inspect`, `pixels`, `record` (with `trace_*`), `perf`, `audit`, `explore`,
    `layout` (assertions, snapshots, annotated screenshots) and `vision` (coordinate targets and
    `os.screenshot`, as Playwright MCP gates coordinate tools).

  Tool failure is `isError` with the error object; protocol failure is a JSON-RPC error. A
  screenshot returns image content plus `Screenshot`. Refs are `w3/e12@7f2m` strings: the adapter
  refuses one of another run of the app and keeps no record of what it showed (ADR-0502), and the app
  validates the handle. `with_no_flag_the_core_methods_are_the_tools` holds the core list and its size, and a
  method belongs to exactly one tier by the type of its column.

  What `flui mcp` and a one-command `flui drive` do with state a call leaves on a connection that
  can end before the caller's next call, which tools reach beyond the app, which MCP revisions are
  served and how events reach a client is ADR-0421 §7 to §10.
- **Inspector:** `flui inspect` starts `tools/flui-inspector`. It is a FLUI app with material
  widgets, built on `flui-driver`: one pane lists the semantics, widget, render or layer tree, whose
  nodes are joined by the `links` ids; one shows the presented frame, where a click picks and a node
  is marked; one lists the properties of the selected node and its counterparts. Under them stand the
  last 300 frames as bars.
  - A click is answered from the rectangles of the reading that is shown (`InspectNode::shown`), so
    it picks what the person sees, also on an app that moved on; a second click there picks what is
    behind. Asking the app (`element.actionability`) answers for its frame now, and for elements that
    act alone.
  - It reads as an observer on a background thread, a frame at a time and with a rest of four times
    what the reading took, so an app that is animating spends at most a fifth of its time on it.
  - The frames come unasked (`window.frame`), each with what it took and the spans of the input
    journal and the app's trail that led to it. The inputs come as `input.entry_added`; what the
    arena decided comes from an input recording the inspector holds, whose decisions are on the
    frames' clock; the code is asked for when a frame is chosen. An event of its own for the arena's
    decisions would say the recording's rows a second time.
  - `--trace DIR` shows a trace in the same panes: its steps in place of the app, the window before
    each and after it, what the step changed (`trace::Difference`) and a strip of all steps to go
    along. It judges a step as `flui drive trace show` does, by `trace::Step::failure`. Doing the
    steps again on an app is `trace replay`, not this.
  - It is built from the FLUI sources the project depends on, so it speaks the app's protocol, and
    it finds the app through the session file (`flui_driver::session`), anew for each connection.
  - Its scenario suite runs headless, over an app of its own.

  When a FLUI defect breaks the inspector, the CLI is the fallback that renders nothing with FLUI:
  `flui drive window snapshot`, `inspect widget-tree|render-tree|layer-tree --json`, `window screenshot -o` and
  `trace show` cover everything the inspector shows except picking on a live image.
  `docs/testing.md` documents that path.

## Introspection and tracing across crates (R50–R55, ADR-0242)

The driver is only as good as what the framework can describe about itself. This part changes the
framework's own description and instrumentation, so the driver, the inspector, devtools, tests and
logs all read one model. The full signatures, the current-state audit and the accept or reject
verdict for each idea are in the
[introspection and tracing survey](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/2026-10-18-flui-introspection-and-tracing.md).
What the driver relies on:

| Piece | Where | Driver consumer |
|---|---|---|
| `Inspect`, `Value`, `Meta`, `Sink`, `Fields`, `InspectTree`, `InspectId`, `Link`, `#[derive(Inspect)]` (resolved through `flui-sdk`) | `flui-foundation::inspect`, `flui-macros` | `inspect.*`, `layout.facts` (paragraph and box facts are `Inspect` fields with units) |
| Owned snapshot (`InspectNode`), typed accessors, structural diff | `flui-protocol` (serde, schemars), `flui-foundation` | protocol replies, layout snapshots, `trace.replay` divergences, report diffs |
| Tree renderer with role styling, compact geometry `Display` | `flui-foundation` | CLI human output, report HTML, error text |
| `View::inspect` (provided method), element `InspectTree` | `flui-view` | `inspect.widget_tree` |
| Render and layer `InspectTree`s | `flui-rendering`, `flui-layer` | `inspect.render_tree`, `inspect.layer_tree` |
| `flui.<subsystem>` targets, phase spans including semantics/commit/submit, primitive fields, TRACE per-root spans | every framework crate | trace rows, perf phases |
| One capture layer, `(target, name)` phase table, `X`-event export | `flui-devtools` (layer and exporter) and the in-app agent | `perf.*`, trace `event` rows, the inspector timeline |
| `CreationSite` and `#[track_caller]` constructors | `flui-foundation`, `flui-widgets`, the widget derive | inspector "go to source", SARIF locations, findings, errors |
| `TreeError<E>` with `TreeContext` | `flui-rendering` (pipeline owner), `flui-view` (build owner) | `platform` error details, trace rows, findings |

The agent installs the capture layer per UI runtime only while a driver session subscribes, and it
partitions by presentation id. The CLI's release mode compiles DEBUG and TRACE call sites out
(ADR-0398) and an agent build is a development build, so a profile is taken from an agent, debug
or `profiling` build.

## Self-contained by construction (R46–R49)

Everything a user needs ships in `flui-driver`, `flui-cli` and the inspector. The rule is
enforced, not just intended.

- **No network beyond the target.** The driver's dependencies carry no HTTP client except
  `ureq`, which the `chrome` lane uses for the one ChromeDriver archive fetch and for the WebDriver
  session a ChromeDriver on the loopback opens. A launch reaches no network unless it allows the
  fetch (`ChromeDriverSource::FetchAllowed`): by default a host without `CHROMEDRIVER` (or the
  directory `CHROMEWEBDRIVER` names) and without a cached copy cannot run the lane, with the
  install hint, which is what `--offline` means. A fetch is HTTPS alone, for the installed
  Chrome's version, or the newest release of its build when that patch is not published, and
  records the binary's SHA-256 and the version fetched beside the binary; a cached copy runs only
  while its hash matches that record, which guards against a torn or replaced file, not against
  someone who can write the cache. A test in `flui-driver` lists the crate's resolved
  dependencies and fails on any other network client (`reqwest`, `hyper` clients, telemetry SDKs).
  Sockets are opened only to loopback, to the `adb`-forwarded port and to the BiDi WebSocket of a
  local ChromeDriver.
- **No model in a check.** No method in `METHODS` calls out to a model. The `vision` group serves
  images to an agent; it never sends them anywhere. R44's advisory rule keeps an agent's opinion
  out of verdicts.
- **Review loop** (`baseline.list`, `baseline.accept`, `baseline.reject`, D; CLI
  `flui drive baselines review`; the inspector's Review view):
  - it walks the `.new` and `.diff` files a run left under the baseline directories, for pixel
    baselines and layout snapshots;
  - it shows expected, actual and diff, the numeric layout diff, and the run's renderer, font set
    and scale;
  - accepting moves `.new` over the baseline, rejecting deletes the `.new`. Nothing is uploaded;
    the review result is the git diff of the baseline files, reviewed in the PR like any change;
  - in CI the same command only lists, since R22 forbids updates there.
- **Reports** (`report.write{formats}`, D):
  - `report.html` is one self-contained file: inline CSS and JS, captures as `data:` URIs within a
    size cap, larger evidence linked relatively. It holds the checks, findings with annotated
    crops, perf charts and the trace's command list, and opens from disk;
  - `junit.xml` gives one testcase per check, with `cannot_verify` as `skipped` carrying its
    reason;
  - `findings.sarif` holds the layout and accessibility findings with their rule ids and node
    refs, plus source locations when a node's element records its creation site (debug builds).
- **Devices** (`device.list`, `device.create`, `device.boot`, `device.wipe`, `device.shutdown`,
  L):
  - the Android lane drives `avdmanager`, `emulator` and `adb`; the iOS lane drives `simctl`;
  - the code moves from `flui-cli/src/commands/emulators.rs` into the lanes, and the CLI keeps
    `flui emulators` as a front end on it;
  - a scenario matrix names devices by profile (`pixel-7-api-35`, `iphone-16-ios-26`), and the
    driver creates missing ones.
- **Flake triage.** `--repeat N` runs each scenario N times and reports a pass rate per check.
  A check that both passed and failed is marked `flaky` in the report and the JUnit output, and its
  verdict is the worst outcome, never the best. Nothing retries a failure into a pass.
- **Licences.** `cargo xtask deps` already applies `deny.toml` to every workspace member, and the
  driver and inspector are members.

## Device checks become scenarios (R35)

| Today | Becomes |
|---|---|
| `windows-a11y` (UIA walk, invoke) | scenario on the driver's scenario app (`a11y_probe` is gone): `os.compare_projection`, semantic actions through UIA and through the agent, the roles page (a page of every role of the role table) |
| `windows-gallery` (built on the integration branch, against `examples/interaction_gallery`, both gone) | the **first scenario ported**, on the driver's scenario gallery until `interaction_gallery` returns: its checks by identifier, synthetic by default and OS input as the certification variant |
| `windows-input` (contract child test + SendInput probe) | scenario: OS mouse, wheel, touch, pen and keys against the scenario gallery, verified through the journal, and a press beside the controls leaving them alone; native recording captured and held against the goldens (`recording.start{native}`) once the driver records native input |
| `windows-notes` | scenario on a note field (`two_screens` is gone): chords, `VK_PACKET` text, IME through `input.inject`; DPI after resize once the driver resizes a window |
| `web-input` (BiDi, wasm probe, JS API) | scenario on the chrome target: the same checks through the agent, and the probe's JS API is deleted |
| `android-input` (adb, uinput, F-key probe, `status.txt`) | scenario on the android target: lane input, journal verification, `recording.row` events replace F12 flush, and `dumpsys` reads stay as lane helpers (`AndroidLane::shell`) |
| `macos-*` (Python, Swift, `screencapture`) | scenarios on the macos target; `tools/device-checks/` is deleted |
| `ios-*` (Swift XCUITest, Python) | scenarios on the ios_simulator target: `ios-input` (the tap and the no-target tap) and `ios-safe-area`; Home and return need a button the lane cannot press, and the `ios-execution` delegate probe's cases drove a probe binary's own protocol, which is no driver scenario |
| `live-smoke` (X11 XTEST; deleted with the probes, #1827) | the device-check scenarios on the x11 target (its press and wheel checks); its occlusion and close checks wait for driver operations that occlude and close a window |

`plan.rs` keeps only build and package steps, and only until `flui-cli`'s build pipeline covers them.
The bespoke probes `android_input_probe` and `web_input_probe` are deleted, and so are their command
channels: F-keys, `status.txt`, `window.fluiProbe`. `interaction_gallery` replaces them as the shared
fixture, with an identifier on every interactive widget.

## Invariants, ownership, lifecycle

- The app owns identity. `ElementId`, `InspectId` and capture ids are minted by the app and
  generation-checked. The client and the MCP adapter hold strings and never mint. The semantic
  `ElementId` is the published node's generational `RenderId` (`flui-semantics/src/agent.rs:476`),
  so a recycled slot is a new identity. Generation exhaustion follows the owning arena, and a test
  pins that the agent refuses a handle it cannot tell apart, never re-binds it (F6). The same
  applies to the element and layer ids that `InspectId` wraps.
- One owner per window serializes jobs (F7). The endpoint keeps a bounded queue per connection
  (`busy` beyond it) and a connection cap. OS lanes take the desktop's input lock (an OS file lock,
  one per user's desktop, in a directory only that user can write: `$XDG_RUNTIME_DIR` where it
  names an existing directory, or else an owner-only `flui-driver-<uid>` in the temporary
  directory on Unix, the user's own temporary
  directory on Windows; `busy` only while another handle holds the lock, a lock file this user
  may only read opened for reading, one it cannot open the driver's I/O failure, never retried),
  so two drivers never interleave real input on one desktop.
- An action past its deadline is withdrawn (F3, ADR-0421 §4). One its window had not taken never
  runs, and the reply names no effect; one it had taken runs, and the reply says `may_have_run`. The
  driver never resends an `Acts` method on timeout; front ends surface the effect.
- Injected contacts and keys are held by the window's runtime under the caller's lease and released
  when the lease ends (F2, R14, ADR-0421). OS
  lanes release what they pressed on drop and on error, as desktop-mcp's `input_held` recovery does.
- The endpoint never runs user code. User code runs only inside owner jobs, after the job's answer
  slot is committed.

## Errors and failures

| Failure | Answer |
|---|---|
| app exits mid-call | `gone{kind: process, exit}`; every later call the same |
| locator matches 0 within the timeout | `not_found` (`retry: when_appears`) with the closest candidates by role and name |
| locator matches more than 1 under `Strict` | `ambiguous{candidates}` |
| actionability never holds | `not_actionable{failed, covered_by}` |
| OS refuses (foreground, covered, held input) | ADR-0080 codes with their data |
| lane missing or unusable | `not_supported{capability}`; the report's cannot-verify list |
| panic in a job | `platform` with the first failure; the agent keeps serving |
| version mismatch at hello | `version{app, client}` |
| capture over the size cap | `invalid_argument` naming the cap; region captures stay available |

## Test strategy

- **Contract tables.** In `flui-protocol`: schema golden `protocol-0.5.json`, containment of 0.4 in
  0.5, the `METHODS` coverage of the CLI and MCP, and wire spellings. In `flui-semantics`: one
  table of locator cases over a fixed tree (each criterion, scoping, strictness, `pick`, unicode case
  folding) and one of actionability (covered, clipped, offscreen, disabled ancestor, unstable).
- **Headless end to end** (`flui_testing::Tester` over `flui_testing::Headless`, on `interaction_gallery`): every
  gesture through `synthetic` and `semantic`, waits on the virtual clock (deterministic frame
  counts), the failure matrix F1 to F10 (app panic, window closed by the action's callback,
  stale handle after slot reuse, exhausted generations, two clients, a timed-out act that runs at
  the next drain), trace record, replay and codegen round trip, and baselines on `rendered-headless`.
- **Agent over a real socket** on Linux CI: a debug example launched by `flui-driver`, driven over
  the socket, killed mid-call (F1). Then the driver is killed, and the test checks that the app
  exits and released its contacts (F2).
- **Lanes.** Each lane's pure mapping code (coordinates, key vocabulary to the OS keycode, BiDi and
  uinput serialization) is table-tested on every host. Each lane's live scenario runs on its
  platform. CI runs Linux x11 under Xvfb and Chrome headless; the rest run on the owner's machine
  or devices, and the PR says which ran (AGENTS.md platform rule).
- **Guards and determinism.**
  - User-activity guard: per lane, a foreign event injected through the OS's own test path (a
    second `SendInput` caller on W, but for a key the lane sent that a screen reader sends on, and a
    second XTEST client on X) aborts the run with
    `interrupted_by_user` and releases everything.
  - A lane with no guard refuses on a `shared` desktop.
  - A wrong window size refuses.
  - A multi-step move is split into single steps (a serialization table).
  - Replay compares positions only for exact lanes (a fidelity table).
- **Performance, audit, exploration.**
  - Perf: a headless table checks frame counts and phase work over a known animation. A live
    run on W and A asserts a scroll budget, and a deliberately slowed build (an injected busy
    frame) must fail it.
  - Audit: one rule table over fixtures with an unnamed button, a reversed focus pair in LTR and
    RTL, an undersized target, and a gesture-only control with and without its alternative.
  - Exploration: each planted defect (a contact left held, an element published twice, a handler that
    fails, an app that ends or hangs) is found, shortened to the steps it needs, and fails again when
    they are taken again.
- **Layout and parity.**
  - Layout rules: one table over fixtures with a label off centre by 6 px, near-miss leading edges
    2 px apart, one uneven gap, sibling overlap in a column, an ellipsized title, content past the
    safe area, and contrast 4.4 vs 4.6 at the WCAG boundary. Each fixture also has a corrected
    twin, which must produce no finding.
  - Assertions report measured numbers.
  - Snapshot: a 1 px glyph shift within tolerance passes, a 6 px move fails with a numeric diff.
  - `audit.screen` with an unavailable rule answers it under `not_checked`, and the report is not
    `pass`.
  - `cargo xtask parity`: a self-test with planted cells (✅ with no scenario, a scenario not
    declaring the row) and a clean matrix.
- **Regression-proof.** Each fix and each new behaviour's test is run with the production hunk
  reverted in an isolated checkout and must fail for the intended reason (AGENTS.md).

## ADRs

- **ADR-0238.** The driver protocol and the `flui-driver` crate. It supersedes ADR-0080 in part: the
  desktop server is retired, the new error codes, `ElementRef` spelling, method envelope. It settles
  ADR-0095's still-Proposed items (finder criteria, handle kinds, effect type, `flui-mcp` becomes
  `flui mcp` over `flui-driver`, shared finder).
- **ADR-0239.** Every debug FLUI app hosts the driver agent; the server moves from `flui-devtools` to
  `flui-app`, every host drives it, there is a transport per platform, and the `driver` feature. It
  supersedes ADR-0095 §3.
- **ADR-0240.** A semantics identifier, exported through AccessKit `author_id`.
- **ADR-0241.** The driver trace format. It is related to ADR-0215, whose recording it embeds.
- **ADR-0403.** The groups and names of the method table and of its events, the wire
  conventions, three reads of the application's state, and the name of an MCP tool. It
  supersedes ADR-0238 §1, §9 and §10 for names only.
- **ADR-0421.** What a call leaves in a window is held by the window's runtime under the caller's
  lease, which ends by a command of the owner's inbox; what `flui mcp`
  lists and hints, the revisions it serves and how events reach a client. It supersedes ADR-0238
  §5 and §9, ADR-0288 §4 and §8, and the clauses its §12 names.

## Risks and open questions

- **No input reaches an iOS Simulator.** The open channels, for the owner (D23): Quartz events on
  the Simulator's window through the macOS lane, on the shared desktop and guarded as that lane
  is, with the screen's place in the window published by no API; and an XCUITest runner, which
  D5's "no Swift" forbids.
- **Layout intent is inferred.** `off_centre` and `near_miss_alignment` infer intent from alignment
  and geometry, so a deliberate optical offset is a false positive. That is why waivers exist, and
  why findings carry their numbers and are reported, not silently fixed. The thresholds start
  strict and are tuned on the gallery and Notes before the lint becomes a default check.
- **A user-activity guard can miss input.** Low-level hooks see what the OS routes through them;
  a remote-desktop client or an accessibility switch device may not. The isolation modes are the
  real protection, and the announcement says so.
- **Windows Sandbox needs Windows Pro/Enterprise and virtualization.** Without it, the second user
  session is the Windows isolation mode; both are documented, and neither is required for
  synthetic runs.
- **Wayland portals ask the user.** RemoteDesktop and ScreenCast need consent per session (a
  restore token reduces it). Headless Wayland CI (weston) has no portal, so x11 stays the CI lane.
- **Presented-frame copy costs a copy per armed frame.** It is one-shot and never runs unrequested.
  The fallback is labelled `rendered`.
- **The web has no OS accessibility tree for FLUI nodes the driver can read, and iOS one only on
  a Simulator.** The Chrome lane reads none of a page's. The Simulator bridges `accesskit_ios`'s
  tree into the Mac's accessibility API on the device's window, through Apple's private
  translation framework, which the public API serves without documenting it: Apple can change
  what it serves, and a recording on a Mac pins the roles it gives (`lane::ios_simulator::roles`):
  DeviceHub's are recorded (Xcode 27.1, `crates/flui-driver/tests/ios/`), Simulator.app's are
  not. Android serves its tree without the identifier, and the bridge serves it as `AXIdentifier`
  where DeviceHub was recorded, so both lanes match the OS tree to the app's own
  (`lane::android::tree`, `lane::ios_simulator::tree`), an identifier an element carries checked
  against its node. R17's cross-check runs on the desktops, Android and the iOS
  Simulator; the selector still works on a device and the web through the agent.
- **Tier H publishing.** `flui-driver` is the first published tier-H crate besides the facade. If
  `cargo xtask workspace` refuses an Evolving kind in tier H, the task amends ADR-0081's kind table
  in ADR-0238 rather than bending the crate.
