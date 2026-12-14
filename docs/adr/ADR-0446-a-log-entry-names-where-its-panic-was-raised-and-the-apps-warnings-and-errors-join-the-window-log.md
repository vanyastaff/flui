# ADR-0446: A log entry names where its panic was raised, and the app's warnings and errors join the window's log

- **Status:** Accepted (2026-12-14)
- **Date:** 2026-12-14
- **Related:** [ADR-0097](ADR-0097-no-process-global-state-gate.md) (§1 and §2 grant the thread-local state they name), [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) and [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (how a panic is contained and reported), [ADR-0402](ADR-0402-a-release-binary-links-the-development-agent-only-through-agent-side.md) (the agent's code is reached only through `AgentSide`), [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) (`window.log` is a journal of the `window` subject)

## Context and problem statement

`window.log` journals the failures a window contained: a view's, a callback's, a frame's and a
sampling panic, a pipeline error and a lost device (`crates/flui-runtime/src/ui_runtime/agent_log.rs`).
An entry carries the panic's text, the lifecycle hook or frame step and the element path. Two things
an agent needs are missing:

- **Where the panic was raised.** `std::panic::catch_unwind` hands back the payload only; the
  `file:line:column` is in `PanicHookInfo::location`, which the process's panic hook sees and
  nothing after it. FLUI has 192 `catch_unwind` calls and 94 `resume_unwind` calls outside tests,
  and the payload of one panic passes through `CaughtPanic`, `FirstPanic`, `PanicRecovery` and
  `RecoveryFailure` before a report is made of it.
- **The application's log.** ADR-0403 names the `log` group "the app's log and failures"; only
  the failures reach it. A `tracing` event at WARN or ERROR, the application's or the framework's,
  is the other half. A subscriber's `Layer::on_event` runs on the emitting thread, on any thread,
  through `&self`, and while the emitting code may hold a `RefCell` borrow of runtime state.

Flutter's `FlutterErrorDetails` carries the `stack` from the throw and the `context` of the catch;
the Dart MCP server's `get_runtime_errors` answers those errors and the app's stderr as text in a
buffer capped at 20 000 characters, and `get_app_logs` answers raw stdout and stderr lines. How
does a FLUI entry name the panic's site, and how does a logged warning or error reach the window's
journal, with no lock on the frame path and nothing in a binary that never serves an agent?

## Decision drivers

- The frame path is synchronous and takes no lock on per-node state (AGENTS.md, "Design stance").
- A subscriber and a panic hook are user code: no runtime state is borrowed while they run, and
  the entry is committed before an event is emitted (ADR-0287).
- A binary that never vends an agent window links none of the agent's code (ADR-0402).
- Process-global state is granted by an ADR or it does not exist (ADR-0097).
- The failure-detail policy decides what text leaves the process: a release build keeps no panic
  text unless the application asks (`FrameFailureDetail`).
- The protocol stays additive: `LogEntryKind` is an open union with `Unknown`, and a new field is
  optional.
- An agent reads levels and targets as values, not as text to parse: FLUI types what Flutter's
  logging view and the Dart MCP server hand over as lines.

## Considered options

1. **A panic site.** a. A chaining panic hook records each panic's location and a fingerprint of
   its text in a ring of the panicking thread; the journal matches an entry to its site by text.
   b. The hook writes one thread-local slot that every catch saves and restores (stack
   discipline) and `CaughtPanic` carries the location to the report. c. Each catch wraps the
   payload in a type that holds the location. d. A backtrace captured in the hook.
2. **The app's log.** a. A `flui-log` layer offers each WARN and ERROR event to a bounded tap of
   the emitting thread, which the UI runtime drains at its safe points. b. The layer pushes into
   a channel the runtime drains (Bevy's `log_layers_ecs`). c. The layer writes into the journal
   directly. d. The agent reads the app's stderr (the Dart MCP server's `get_app_logs`).

## Decision

Chosen: 1a and 2a.

### §1. A panic entry names its site, matched by the text of the panic

- When an agent is first handed a window in the process, the agent's owner side installs a panic
  hook once (`std::sync::Once`). The hook wraps the one it found (`take_hook`, then `set_hook`)
  and runs its own part first, then the previous hook, so the panic is still printed.
- Its own part writes `PanicSite { file: Box<str>, line: u32, column: u32, text: Option<u64> }`
  into `PANIC_SITES`, a ring of the 16 newest panics of the panicking thread
  (`thread_local!`, `RefCell<VecDeque<PanicSite>>`): `location()` gives the site,
  `payload_as_str()` the text, whose `FxHasher` hash is the fingerprint. It reaches the ring with
  `try_with` and `try_borrow_mut` and records nothing when either fails, so the hook cannot
  panic: a panic inside the hook aborts the process.
- Building a panic entry (`ViewPanic`, `CallbackPanic`, `FramePanic`, `SamplingPanic`) whose text
  the policy keeps, the journal hashes that text the same way and takes, from the journaling
  thread's ring, the newest site with the same fingerprint; the site leaves the ring. The entry
  carries it as `location: Option<SourceLocation>` (`flui_protocol::build::SourceLocation`,
  `file`, `line`, `column`).
- The site follows the text: no text kept, no site (`FrameFailureDetail::Redacted`), since a
  site names the application's source files. A payload with no text (`panic_any`) has no
  fingerprint and gets no site.
- The hook and the ring live in `flui-runtime`'s agent journal, reached only through
  `AgentSide`, so a binary that never vends a window installs no hook and links neither.
- Known limits, each named where the site is documented: a host that replaces the hook later
  without calling the one it took ends the recording; with `panic = "abort"` nothing is caught;
  two panics with the same text at two sites among the thread's 16 newest give the newer site;
  a panic raised on another thread and resumed on this one has no site here.
- ADR-0097 grants `PANIC_SITES` (a thread's own panics have no other owner) and the hook's
  `Once` (class `process`: the process has one panic hook).

### §2. A warning or error the app logs is an entry of kind `log`

- `flui-foundation` owns the seam, `flui_foundation::log_tap`: `TAP`, a `thread_local!` that is
  closed until a UI runtime opens it. `LogTap::open(ui_runtime, keeps_text)` returns the `!Send`
  handle that holds it open, and `None` while another runtime of the thread holds it. Dropping
  the handle closes it.
- `flui-log`'s `LogTapLayer`, part of every stack `setup` installs, offers each event at WARN or
  ERROR whose target does not start with `flui.failure` to the thread's tap:
  `log_tap::offer(level, target, message)`, where `message` is a closure the tap calls only when
  it is open and keeps text. The message is the event's `message` field and its other fields as
  `name=value`, each under the field classification of `flui_log::privacy`. The layer formats
  before it borrows the tap and emits nothing itself. A closed tap costs the level test and one
  thread-local read.
- `TappedEvent { address: Option<PresentationAddress>, level: TapLevel, target: Box<str>,
  message: Option<String> }`. The address is the tap's current presentation, which
  `log_tap::in_presentation` sets for a guard's life; the runtime's `presentation_span` sets it
  beside the span it enters, so one guard opens both.
- The tap holds at most 256 events (`log_tap::EVENTS_HELD`); an offer into a full tap drops the
  oldest and counts it as missed.
- The UI runtime opens the tap when an agent is first handed a window, with `keeps_text` from its
  `FrameFailureDetail`, and updates it when the policy changes. At the end of its command drain,
  of each frame and of each owner turn without a frame, its agent owner side drains the tap and
  journals each event: to the window its address names when an agent holds that window, and,
  with no address, to every window of the runtime an agent holds. An event whose address names
  another runtime is dropped. `missed` events take sequence numbers in each window that would
  have received them, so a reader's `dropped` counts them.
- The entry: `LogEntryKind::Log` (`"log"`), `level: Option<LogLevel>` (`warn`, `error`),
  `target: Option<String>`, `message` as the tap kept it, `frame_dropped: false`.
- The framework's own report of a contained failure, which the journal already holds as a
  failure entry, is emitted under the target `flui.failure`, and so is the report that the
  journal itself panicked. The entry is committed before that event is emitted
  (`UiRuntime::deliver_failure_report`), so the layer never sees a failure before its entry.
- ADR-0097 grants `TAP` (a `tracing` event is delivered on the emitting thread, and the UI
  runtime of that thread is its one reader).

### Consequences

- Good, because an agent reads where a view, a callback, a frame step or a sampling stage
  panicked without a backtrace, and reads the app's warnings and errors with their level and
  target in the order and journal its failures use.
- Good, because no catch site changes: a `resume_unwind` does not run the hook, so the site
  recorded at the raise is the one a later report matches.
- Good, because a binary that never vends a window installs no hook, opens no tap and journals
  nothing; a closed tap costs one thread-local read per WARN or ERROR event.
- Bad, because matching by text can name the wrong site when two sites raise the same text close
  together, and names none when a host replaces the hook without chaining.
- Bad, because an event logged with no presentation current reaches every window an agent holds
  in that runtime.
- Neutral, because a host that installs its own subscriber (`SubscriberPolicy::Inherit`) has no
  `LogTapLayer` unless it adds one, and its agent sees failures only.

### Confirmation

- `crates/flui-runtime/tests/contracts/agent_log.rs`: `a_panic_entry_names_the_line_that_raised_it`
  (a view's build, a callback, a frame segment and a sampling stage, each against the `line!()`
  of its `panic!`) and `a_warning_the_app_logs_is_an_entry_of_the_window_log` (a view's build
  logs a warning; `window.log` returns it with its level, target and message).
- `ui_runtime::agent_log`'s tests: an entry under `Redacted` carries no site; a site is taken once;
  the newest of two same-text sites is taken; missed events count in `dropped`; an unaddressed
  event reaches every window an agent holds.
- `flui_foundation::log_tap`'s tests: a closed tap calls no message closure; a full tap drops the
  oldest and counts it; a second runtime of the thread cannot open the tap; the presentation guard
  restores the previous one.
- `flui-log`'s `log_tap_layer` tests: an INFO event and a `flui.failure` event are not offered; a
  `.private` field is redacted and a `.public` one kept.

## Pros and cons of the options

### 1a. A hook records each site in a thread's ring; the journal matches by text

- Good, because the catch sites, the panic types and the payload stay as they are.
- Good, because a re-raised payload keeps its site: the hook ran once, at the raise.
- Bad, because the match is by text, not by identity (see Consequences).

### 1b. One slot, saved and restored by every catch, carried by `CaughtPanic`

- Good, because the site travels with the payload it belongs to.
- Bad, because every catch has to keep the discipline: the 192 raw `catch_unwind` calls break it
  until each is moved, and a `resume_unwind` has to restore the slot by hand.

### 1c. A payload that wraps the location

- Good, because identity is exact.
- Bad, because a payload's type is its contract: `#[should_panic(expected)]`, a caller's
  `downcast_ref::<&str>` and salsa-style `resume_unwind` markers see a type they do not know.

### 1d. A backtrace captured in the hook

- Good, because it is the most an agent could learn (Sentry's panic integration).
- Bad, because capturing one costs milliseconds per panic and allocates, a failure repeating every
  frame pays it each frame, and symbolication needs debug info the location does not.

### 2a. A bounded tap of the emitting thread, drained by its runtime

- Good, because the layer takes no lock and touches no runtime state, so an event logged under a
  runtime borrow is safe.
- Good, because the runtime journals at points where no borrow is held and its readers' wakers can
  run.
- Bad, because an event from a thread with no runtime is not journaled.

### 2b. A channel the runtime drains

- Good, because events of every thread arrive.
- Bad, because a bounded channel blocks or locks; Bevy's example uses an unbounded
  `std::sync::mpsc` channel, which is no bound.

### 2c. The layer writes the journal

- Bad, because the layer would borrow runtime state that the emitting code may hold, and run
  readers' wakers inside a subscriber.

### 2d. The agent reads stderr

- Good, because it needs nothing in the app.
- Bad, because a line has no level, target or window, and a release build's sink is not stderr on
  every platform (logcat, unified logging).

## More information

- The hook's order of calls and the abort on a panic inside the hook: `std::panicking`,
  <https://doc.rust-lang.org/src/std/panicking.rs.html>. `PanicHookInfo::payload_as_str` is stable
  since Rust 1.91 (<https://github.com/rust-lang/rust/issues/125175>); `update_hook`, which would
  chain without the window between `take_hook` and `set_hook`, is unstable
  (<https://github.com/rust-lang/rust/issues/92649>).
- A hook writing a thread-local read after `catch_unwind`: `tokio-unix-ipc`'s `panic.rs`,
  <https://docs.rs/tokio-unix-ipc/0.4.0/src/tokio_unix_ipc/panic.rs.html>.
- `FlutterErrorDetails`: <https://api.flutter.dev/flutter/foundation/FlutterErrorDetails-class.html>;
  the Dart MCP server's `get_runtime_errors` and `get_app_logs`:
  <https://github.com/dart-lang/ai/tree/main/pkgs/dart_mcp_server/lib/src/mixins>.
- Bevy's log capture: <https://github.com/bevyengine/bevy/blob/main/examples/app/log_layers_ecs.rs>.
- Revisit §1 if an agent reports a wrong site: carrying the site with the payload (1b) is then the
  next step.
