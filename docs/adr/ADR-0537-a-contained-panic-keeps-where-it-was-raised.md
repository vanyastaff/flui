# ADR-0537: A contained panic keeps where it was raised, and a log entry names it

- **Status:** Accepted (2026-12-25)
- **Date:** 2026-12-14
- **Related:** [ADR-0097](ADR-0097-no-process-global-state-gate.md) §2 (the `diagnostic` class
  that holds this record's thread-local state), [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)
  and [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (how a panic is
  contained and its first payload kept), [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md)
  (the agent's code is reached only where a window is vended), [ADR-0405](ADR-0405-an-elements-view-independent-code-is-compiled-once.md)
  (a cold path behind a generic is one non-generic function)
- **Sources:** `rust-lang/rust@1.100.0` `library/std/src/panicking.rs`; `dart-lang/ai@b30847e604`
  `pkgs/dart_mcp_server/lib/src/mixins/dtd.dart`; Flutter 3.50.1
  `packages/flutter/lib/src/foundation/assertions.dart`

## Context and problem statement

`window.log` journals the failures a window contained (`crates/flui-runtime/src/ui_runtime/agent_log.rs`).
An entry for a view's, a callback's, a frame segment's or a sampling panic carries the panic's
text, the hook or frame step (`site`) and the element path, but not the `file:line:column` of the
`panic!`. `std::panic::catch_unwind` returns the payload only; the location is in
`PanicHookInfo::location`, which only the process's panic hook sees.

The payload a report reads has travelled. `flui_foundation::panic` catches it in
`FirstPanic::contain` (through which `catch` and the owner seams catch) or in `PanicRecovery`'s
`RecoveryScope::run_classified` (through which notifier delivery, `commit_into`'s outbox and the
sampling stages catch); the first of several is kept and the rest discarded; it is resumed
(`FirstPanic::resume`, `CaughtPanic::raise`, `PanicRecovery::finish`) and caught again, or moved
to the owner thread before it is reported. Dozens of other sites catch with a raw `catch_unwind`
under `#[expect(clippy::disallowed_methods, reason = "…")]`. Std's own messages repeat: every
`Option::unwrap()` on a `None` panics with the same text, so two views that do it in one frame
panic with payloads nothing tells apart.

Flutter's `FlutterErrorDetails` keeps the `stack` of the throw beside the exception; the Dart MCP
server's `get_runtime_errors` returns those errors as text. How does a FLUI entry name the line of
its own panic, never another's, with no lock on the frame path and no hook in a binary that never
serves an agent?

## Decision drivers

- A location belongs to one panic: two panics with the same text are told apart (AGENTS.md,
  "Recurring defects": identity compared by label).
- A payload whose raise cannot be told apart gets no location, never a wrong one.
- The frame path takes no lock, and a release build pays nothing.
- A binary that never vends an agent window installs no hook (ADR-0402).
- A location names the application's source files, so the failure-detail policy decides whether
  it leaves the process (`FrameFailureDetail`).
- The payload's type stays the panic's own: `downcast_ref::<&str>`, `#[should_panic(expected)]`
  and markers resumed through `resume_unwind` keep working.
- The protocol stays additive: a new field is optional.

## Considered options

1. **Match by text.** The hook records each raise's location and a fingerprint of its text; the
   report takes the newest record with its text.
2. **A slot each catch saves and restores**, moved into `CaughtPanic`.
3. **A location bound to the payload's heap address** in a process table, read at the report.
4. **A payload that wraps its location.**
5. **A location the catching primitive takes and carries beside the payload.** The hook appends
   each raise to a ring of the panicking thread; each catch of `flui_foundation::panic` takes the
   record of its own raise and its holder (`FirstPanic`, `CaughtPanic`, `PanicRecovery`,
   `RecoveryFailure`) keeps it next to the payload; a resume records it again for the next catch.
6. **A backtrace captured in the hook.**

## Decision

Chosen: option 5, in builds with `debug_assertions` only.

### §1. The hook records each raise in a ring of the panicking thread

- `flui_foundation::panic::location::install_hook()` installs, once per process
  (`std::sync::Once`), a hook that wraps the one it found (`take_hook`, then `set_hook`): its own
  part runs first, then the previous hook, so the panic is still printed. It skips the install
  while `thread::panicking()`, where `take_hook` panics and would poison the `Once`; the next call
  installs it.
- Its part appends `Raise { seq, location, fingerprint, resumed: false }` to `RAISES`, the
  thread's ring of its 16 newest records (a `thread_local!` `RefCell<VecDeque>`, beside a
  const-initialized `Cell<u64>` counter that has no destructor). `PanicLocation { file: Box<str>,
  line: u32, column: u32 }` is copied from `PanicHookInfo::location`; the fingerprint is the
  payload's `TypeId` and an `FxHasher` hash of `payload_as_str`. Std hands the hook the payload
  type the caught box holds (`StaticStrPayload`, `FormatStringPayload`, `Payload<A>`). The hook
  reaches the ring with `try_with` and `try_borrow_mut` and records nothing when either fails: a
  panic inside a hook aborts.
- The agent's code calls `install_hook` where the first window of the process is vended
  (`UiRuntime::dev_agent_window`, which only `AgentWindowSource::dev_agent` names), so a binary
  that never vends one installs no hook and every ring stays empty.

### §2. Each catch of `flui_foundation::panic` claims its own raise

- Before it runs its closure, a catch reads the counter: its mark. When it catches, one
  non-generic `#[cold]` `#[inline(never)]` function claims a record for the payload:
  - it looks at the records after the mark whose fingerprint is the caught payload's;
  - the newest is taken when it is a resume record (§3), since a resume records it immediately
    before it unwinds;
  - otherwise one candidate is taken, and two or more give none: a raise caught inside the run by
    a raw `catch_unwind` and dropped is indistinguishable from this one;
  - every record after the mark leaves the ring, taken or not: the run is over, so each raise in
    it was this catch's or was caught inside, and none may be claimed by an enclosing catch.
- The claiming catches are `FirstPanic::contain` (and so `catch`), `RecoveryScope::run_classified`
  (and so every `PanicRecovery` run, retire and boundary), and the catches that discard what they
  catch: `drop_contained`, `discard_payload`'s loop and `finish_reporting`'s report. A catch that
  resumes at once (`with_failure_latch`) claims nothing, so the record waits for the catch that
  keeps the payload.
- The mark read and the claim reach the thread-locals with `try_with`; a destroyed ring (a catch
  run from another thread-local's destructor) gives no location.

### §3. The holder carries the location, and a resume records it again

- `FirstPanic` keeps the location of the payload it holds (`FirstPanic::held_location`), and
  `CaughtPanic` (`CaughtPanic::location`), `PanicRecovery`'s first failure and
  `RecoveryFailure` (`RecoveryFailure::location`) keep it beside theirs. `absorb`, `into_caught`,
  `From<CaughtPanic>`, `into_failure` and `capture_failure` hand it on with the payload. A payload
  handed on as a bare `Box<dyn Any + Send>` (`into_payload`, `record`, `fold`,
  `capture_classified`) leaves its location behind; `into_payload` appends a resume record that
  names no line, so a catch that takes the box after a bare `resume_unwind` gives none rather than
  the line of another raise with the same text.
- The framework's own holders that kept a bare payload between its catch and its report keep a
  `CaughtPanic` instead: `flui_view`'s unmount hooks and child containment, the UI runtime's
  sibling failures of a lifecycle pass, the raster host's first panic of a window's frames, the
  raster executor's `SlotFailure::Panicked` and its draw results, the GPU device worker's answers,
  the driver's lane answers, `flui_foundation::claim`'s deliveries, the image cache's decode,
  `flui-native`'s call point and its Linux drag sources.
- A framework site that resumes a payload a claiming catch took resumes it through its holder
  (`FirstPanic::resume`, `CaughtPanic::raise`), never as a bare box through `resume_unwind`, which
  would drop the location the catch claimed and leave the next catch nothing to claim.
- `FirstPanic::resume`, `CaughtPanic::raise` and `PanicRecovery::finish` append a resume record
  (`resumed: true`, the carried location or none, the payload's fingerprint) to the resuming
  thread's ring before `resume_unwind`, which does not run the hook. So a payload resumed on the
  owner thread after a worker caught it keeps the worker's line.
- In a build without `debug_assertions` the hook, the ring, the mark and the claim compile to
  nothing and the carried location is a zero-sized field: every location is `None`.

### §4. A report keeps the location where the policy keeps text

- `FrameFailureKind::SegmentPanic`, `SamplingPanic`, `RecoveredPanic`, `PaintPanic`,
  `CallbackPanic` and `DestructorPanic` carry `panic_location: Option<PanicLocation>`, kept under
  `FrameFailureDetail::Verbatim` and dropped under `Redacted`, whether or not the payload has
  text. The name tells it from the location of the code a report is about, such as a recovered
  panic's element path.
- The readers pass the holder's location: the frame segment's `CaughtPanic`, the sampling
  stage's `RecoveryFailure`, `UiRuntime::report_contained_panic(address, payload, location)` for a
  callback, and `flui_view::owner::RecoveredPanic::from_payload` and `with_error`, which take the
  location beside the payload, since the payload is gone when the frame reports the record.
  `RecoveredPanic` keeps it as `panic_location`, and so does `flui_rendering`'s `PaintPanic`,
  which the paint pass fills from the `CaughtPanic` of the paint (ADR-0478 §5).
- `window.log`'s `LogEntry` gains `panic_location: Option<SourceLocation>`
  (`flui_protocol::overlay::SourceLocation`: `file`, `line`, `column`), skipped when absent.
  `PROTOCOL_VERSION` moves to 0.84, whose schema only adds the field.

### §5. Process-global state

`RAISES`, its counter, the `seq` of its newest eviction and the hook's `Once` exist only in builds
with `debug_assertions`, and no behaviour reads them: they fill a report's `panic_location`, which
no code branches on. That is ADR-0097 §2's `diagnostic` class, so this record adds no entry to its
list.

### Known limits

- A host or test that replaces the panic hook after the agent installed it, without calling the
  one it took, ends the recording; one that restores an older hook does the same, and the `Once`
  does not install it again.
- Under `panic = "abort"` nothing is caught.
- A raise caught by a raw `catch_unwind` and resumed through a bare `resume_unwind` has no resume
  record; when a same-text raise caught inside the same run left its record, that record is the
  only candidate and names the wrong line. `catch_unwind` is a disallowed method with a named
  reason at each site.
- A payload handed on as a bare box leaves its location behind, and its report names no line.
  The holders that still do are listed in
  [gaps](../gaps.md#panic-holders-that-hand-a-payload-on-without-its-location): the text-store
  owner calls, the scheduler's cleanup custody, the capability retire, the terminal failure slot,
  the native call point and the Windows text services.
- More than 16 records on one thread before their catch evict the oldest: a catch whose run lost
  a record to eviction gives no location for a raise it did not see resumed, so a same-text
  survivor does not stand in for the evicted record.
- A release build reports no location under any policy.
- Between `take_hook` and `set_hook`, a panic on another thread runs std's default hook only
  (`update_hook`, which closes that window, is unstable).

### Consequences

- Good, because each entry names the line of its own panic: two views that `unwrap()` a `None` in
  one frame name their two lines, and a panic caught on a worker and resumed on the owner thread
  names the worker's line.
- Good, because the payload's type and every catch outside `flui_foundation::panic` stay as they
  are.
- Good, because a release build compiles none of it, and a debug build that never vends a window
  has empty rings: a catch reads one counter.
- Bad, because the holders grow by one field in a debug build, and a report reader passes one
  more argument.
- Bad, because a payload handed on bare loses its location, and a raise whose record was evicted
  or never made gets none.

### Confirmation

- `crates/flui-runtime/tests/contracts/agent_log.rs`, through a headless host whose development
  agent holds the window, so the hook is the one the agent installs:
  `a_view_whose_build_panics_reaches_the_log_and_the_stream` (the entry names the file and line of
  the view's panic), `two_panics_with_one_text_name_their_own_lines` (two views panic with one
  text in one frame, and each entry names the line of its own view) and
  `a_callback_panic_names_the_line_of_its_callback` (a press the agent asks for panics in its
  callback, and the owner turn's entry names the callback's line).
- `ui_runtime::agent_log`'s tests: `a_contained_callback_panic_is_an_entry_once_an_agent_holds_the_window`
  (the journal copies a report's location into its entry under `Verbatim`) and
  `an_entry_keeps_only_the_text_the_runtime_keeps` (the same report under `Redacted` names none).
- `an_escaped_segment_panic_is_contained_to_its_own_presentation_and_the_sibling_still_frames`: a
  frame segment's report names the probe's line in a debug build and none in a release build.
- `flui-rendering`'s `a_paint_panic_report_names_where_it_was_raised` (the paint pass's report
  names the line the paint panicked at) and `flui-runtime`'s
  `a_paint_panic_report_names_its_line_under_verbatim_only` (the frame's report keeps it under
  `Verbatim` and names none under `Redacted`).
- `flui-foundation`'s integration tests, module `panic_location`, each installing the hook and
  each asserting a located control beside every `None` it asserts:
  - a caught payload is located at its `line!()`, through `catch`, `FirstPanic::contain` and
    `PanicRecovery`;
  - two same-text panics delivered under one `PanicRecovery` and resumed into a `catch` give the
    first's line, and the second's record is not taken by the enclosing catch;
  - a payload resumed into an outer catch keeps its raise's location, and one moved to another
    thread and resumed there keeps it too;
  - a raise caught by a raw `catch_unwind` inside the run beside a same-text raise gives none;
  - a payload whose record was evicted by 16 newer ones gives none, also beside a same-text record
    raised after it;
  - installing during an unwind leaves the `Once` usable, and the installed hook calls the one it
    found.

## Pros and cons of the options

### 1. Match by text

- Bad, because std's messages repeat: reports drained oldest first take the newest same-text
  record, so two `unwrap()`s in one frame swap their lines, and a record left by a discarded
  payload is taken by a later report. The first design review of this record found both.

### 2. A slot each catch saves and restores

- Bad, because one slot holds one raise: a panic in a destructor run during the unwind overwrites
  it, and a payload moved into `PanicRecovery` or to another thread leaves it behind.

### 3. A location bound to the payload's heap address

- Good, because a report reads it by reference, with no new argument.
- Bad, because a freed address is reused at once by the next box of the same size, and a payload
  freed outside `discard_payload` leaves a binding a later same-text payload reads; and
  `discard_payload` would take the table's lock on every discard in every binary. The second
  design review of this record found both.

### 4. A payload that wraps its location

- Bad, because a payload's type is its contract: a caller's `downcast_ref::<&str>` and markers
  resumed through `resume_unwind` see a type they do not know.

### 5. A location the catching primitive takes and carries

- Good, because the location is claimed once, by the catch that caught it, and travels with the
  holder that owns the payload, across folds, resumes and threads.
- Good, because ambiguity gives none: two candidates after one mark are refused, not guessed.
- Bad, because a payload that leaves the holders as a bare box loses its location.

### 6. A backtrace captured in the hook

- Good, because it is the most an agent could learn.
- Bad, because a capture allocates and costs milliseconds per panic, a failure that repeats every
  frame pays it every frame, and symbolication needs debug info a location does not.

## More information

- Std's hook payloads: `panic_handler`'s `StaticStrPayload` (a `&'static str`) and
  `FormatStringPayload` (a `String`) are what `PanicHookInfo::payload` shows and what the caught
  box holds; `resume_unwind`'s `RewrapBox` hands the same box on without running the hook
  (`library/std/src/panicking.rs` at 1.100.0). `PanicHookInfo::payload_as_str` is stable since
  1.91.
- `get_runtime_errors`: `dart-lang/ai@b30847e604`
  `pkgs/dart_mcp_server/lib/src/mixins/dtd.dart:1533`; `FlutterErrorDetails.stack`: Flutter 3.50.1
  `packages/flutter/lib/src/foundation/assertions.dart`.
- The app's own warnings and errors (#3515) are a separate decision: ADR-0403 reserves the `log`
  group for them.
