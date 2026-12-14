# ADR-0446: A contained panic keeps where it was raised, and a log entry names it

- **Status:** Proposed (2026-12-14)
- **Date:** 2026-12-14
- **Supersedes:** [ADR-0097](ADR-0097-no-process-global-state-gate.md) §2 only (its list of
  permanent global state gains three named entries: the panic-location ring of a thread, the
  table of located payloads and the `Once` of the location hook)
- **Related:** [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md)
  and [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (how a panic is
  contained and its first payload kept), [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md)
  (the agent's code is reached only through `AgentSide`), [ADR-0405](ADR-0405-an-elements-view-independent-code-is-compiled-once.md)
  (a cold path behind a generic is one non-generic function)
- **Sources:** `rust-lang/rust@1.100.0` `library/std/src/panicking.rs`; `dart-lang/ai@b30847e604`
  `pkgs/dart_mcp_server/lib/src/mixins/dtd.dart`; Flutter 3.50.1
  `packages/flutter/lib/src/foundation/assertions.dart`

## Context and problem statement

`window.log` journals the failures a window contained (`crates/flui-runtime/src/ui_runtime/agent_log.rs`).
An entry for a view's, a callback's, a frame's or a sampling panic carries the panic's text, the
hook or frame step (`site`) and the element path, but not the `file:line:column` of the `panic!`.
`std::panic::catch_unwind` returns the payload only; the location is in
`PanicHookInfo::location`, which only the process's panic hook sees.

What a report reads is a payload that has travelled: caught by `FirstPanic::contain` (through
which `catch` and every owner seam catch), held as the first of several, folded through
`PanicRecovery`, resumed and caught again, or moved to the owner thread from a raster or worker
thread before the runtime reports it. Every report reads the payload by reference at one of a few
points: `FrameFailureDetail::panic_text(payload)` in `flui-runtime` and
`RecoveredPanic::from_payload`/`with_error` in `flui-view`. Std's own panic messages repeat:
every `Option::unwrap()` on a `None` has the same text, so two views that do it in one frame
panic with identical payloads.

Flutter's `FlutterErrorDetails` keeps the `stack` of the throw beside the exception; the Dart MCP
server's `get_runtime_errors` returns those errors as text. How does a FLUI entry name the line of
its own panic, never another's, with no lock on the frame path and no hook in a binary that never
serves an agent?

## Decision drivers

- A location belongs to one panic: two panics with the same text are told apart (AGENTS.md,
  "Recurring defects": identity compared by label).
- A payload that cannot be located gets no location, never a wrong one.
- The frame path takes no lock, and `contain`'s success path stays one thread-local load more than
  today at most.
- A binary that never vends an agent window installs no hook (ADR-0402).
- The failure-detail policy decides what leaves the process: a location names the application's
  source files, so it follows the text (`FrameFailureDetail`).
- The payload's type stays the panic's own: `downcast_ref::<&str>`, `#[should_panic(expected)]`
  and markers resumed through `resume_unwind` keep working.
- The protocol stays additive: a new field is optional.

## Considered options

1. **Match by text.** The hook records each panic's location and a fingerprint of its text in a
   ring of the panicking thread; the journal takes the newest site with the report's text.
2. **A slot the catch saves and restores.** The hook writes one thread-local slot; each catch
   saves it on entry, restores it on exit and moves it into `CaughtPanic`.
3. **A location carried beside the payload.** The hook appends to a ring; `FirstPanic::contain`
   takes the record of its own panic, and `FirstPanic`, `CaughtPanic`, `PanicRecovery` and
   `RecoveredPanic` hold `Option<PanicLocation>` next to the payload through every hand-off.
4. **A payload that wraps its location.** Each catch replaces the payload with a type that holds
   the original and the location.
5. **A location bound to the payload at the catch.** The hook appends to a ring of the panicking
   thread; `FirstPanic::contain` takes the record of its own panic and binds it to the payload it
   caught, by the payload's heap address; a report reads it by reference, as it reads the text.
6. **A backtrace captured in the hook.**

## Decision

Chosen: option 5.

### §1. The hook records each raise in a ring of the panicking thread

- `flui_foundation::panic::location::install_hook()` installs, once per process
  (`std::sync::Once`), a hook that wraps the one it found (`take_hook`, then `set_hook`): its own
  part runs first, then the previous hook, so the panic is still printed.
- Its part appends `Raised { seq: u64, location: PanicLocation, fingerprint: Fingerprint }` to
  `RAISED`, the thread's ring of its 16 newest raises (`thread_local!`, a `RefCell<VecDeque>`
  beside a `Cell<u64>` counter). `PanicLocation { file: &'static str, line: u32, column: u32 }`
  comes from `PanicHookInfo::location`; `Fingerprint` is the payload's `TypeId` and an
  `FxHasher` hash of `payload_as_str`. It reaches the ring with `try_with` and `try_borrow_mut`
  and records nothing when either fails: a panic inside a hook aborts.
- A raise reaches the hook once: `resume_unwind` does not run it (std's `RewrapBox`), so a
  resumed payload keeps the record of its raise.
- The agent's owner side calls `install_hook` when the first window of the process is handed to
  an agent, through `AgentSide`, so a binary that never vends one installs no hook and every ring
  stays empty. It skips the call while `thread::panicking()`: `take_hook` panics on an unwinding
  thread, which would poison the `Once`, and the next hand-over installs it.

### §2. The catch binds its own raise to the payload it caught

- `FirstPanic::contain` reads the thread's counter on entry (the mark). On `Err`, a non-generic
  `#[cold]` `#[inline(never)]` function takes from the ring the newest record after the mark
  whose fingerprint is the caught payload's, removes it, and binds it to the payload: an entry
  `(address, fingerprint, location)` in `LOCATED`, a process table of the 64 newest bindings
  behind `CrossThreadMutex`, keyed by the address of the payload's heap allocation.
- The record is the catch's own: a raise before the mark belongs to an earlier catch, and a raise
  caught inside this run was taken by the inner catch. A payload that was resumed into this run
  has no record after the mark and keeps the binding it already has, since `resume_unwind` moves
  the same allocation.
- A binding lives while its payload does: `discard_payload`, through which `FirstPanic`,
  `CaughtPanic` and `PanicRecovery` destroy every payload nobody resumes, removes it. A
  zero-sized payload (`panic_any(())`) has no address of its own and is never bound.
- `flui_foundation::panic::location::of(payload: &(dyn Any + Send)) -> Option<PanicLocation>`
  answers the binding whose address and fingerprint are the payload's. A payload caught by a raw
  `catch_unwind` (the sites that carry `#[expect(clippy::disallowed_methods, reason = "ADR-0287 …")]`)
  or raised while no hook was installed has none.

### §3. A report keeps the location where it keeps the text

- `FrameFailureDetail::panic_text(payload)` returns the location beside the text, from
  `location::of`, and `PanicText::Redacted` comes with none. `FrameFailureKind::SamplingPanic`,
  `SegmentPanic`, `RecoveredPanic` and the callback report carry `location: Option<PanicLocation>`.
- `flui_view::owner::RecoveredPanic` reads `location::of(payload)` when it is built from a
  payload, since the payload is gone by the time the frame reports it, and the runtime keeps it
  under the same policy as `payload_text`.
- `window.log`'s `LogEntry` gains `location: Option<SourceLocation>`
  (`flui_protocol::build::SourceLocation`: `file`, `line`, `column`), skipped when absent.
  `PROTOCOL_VERSION` moves to 0.44.

### §4. Process-global state

This record adds three entries to ADR-0097 §2's list by name, as ADR-0419 §3 added
`OWNER_VALUES`: `RAISED` and its counter (a thread's own raises; the hook runs on the panicking
thread and has no other place to write), `LOCATED` (a payload crosses threads, so its binding
cannot live in one), and the hook's `Once` (class `process`: the process has one panic hook). No
other static follows from it.

### Known limits

- A host or test that replaces the panic hook after the agent installed it, without calling the
  one it took, ends the recording; one that restores an older hook does the same, and the `Once`
  does not install it again.
- Under `panic = "abort"` nothing is caught.
- Two raises with the same text after one mark, one of them caught by a raw `catch_unwind` inside
  the run, can give the outer catch the inner raise's location. A raw catch is a disallowed method,
  so each one is a named site.
- More than 16 raises on one thread before their catches evict the oldest records, whose payloads
  get no location; more than 64 live located payloads evict the oldest bindings.
- Between `take_hook` and `set_hook`, a panic on another thread runs std's default hook only
  (`update_hook`, which closes that window, is unstable).

### Consequences

- Good, because each entry names the line of its own panic: two views that `unwrap()` a `None` in
  one frame name their two lines, and a panic raised on a worker and reported on the owner thread
  names the worker's line.
- Good, because no payload type, catch site signature or hand-off changes: the reports already
  read the payload by reference, and `of` is one more read beside `payload_text`.
- Good, because a binary that never vends a window installs no hook, so its rings and table stay
  empty and the catch's cold path finds nothing.
- Bad, because `contain` reads one thread-local counter on every call, panic or not.
- Bad, because a panic on a thread that never ran `contain` (a raw catch, an OS callback outside
  `os_entry`) gets no location.

### Confirmation

- `crates/flui-runtime/tests/contracts/agent_log.rs`:
  `a_panic_entry_names_the_line_that_raised_it` (a view's build, a callback, a frame segment and a
  sampling stage, each against the `line!()` of its `panic!`);
  `two_panics_with_one_text_name_their_own_lines` (two views `unwrap()` a `None` in one frame);
  `a_redacted_entry_names_no_location`.
- `flui-foundation`'s `panic_location` tests: a caught payload is located at its `line!()`; two
  same-text payloads in one run are located apart; a payload resumed into an outer catch keeps its
  raise's location; a payload caught on a worker thread and read on another is located; a payload
  caught by a raw `catch_unwind` while a located one of the same text is held gets none; a
  `panic_any(())` payload gets none; a discarded payload's binding is removed; the ring keeps 16
  records and the table 64 bindings; installing during an unwind does not poison the `Once`; the
  installed hook calls the previous one.
- Each test that installs a hook runs in a process of its own (nextest), so a test that asserts
  no location sees no hook.

## Pros and cons of the options

### 1. Match by text

- Good, because no catch changes.
- Bad, because std's messages repeat: reports drained oldest first take the newest same-text site,
  so two `unwrap()`s in one frame swap their lines, and a record left by a discarded payload is
  taken by a later report whose own raise was never recorded. The design review of this record
  found both.

### 2. A slot the catch saves and restores

- Good, because the location travels with the catch that took it.
- Bad, because one slot holds one raise: a panic in a destructor run during the unwind overwrites
  it, and a payload moved to `PanicRecovery` or another thread leaves it behind.

### 3. A location carried beside the payload

- Good, because identity is exact while the payload stays inside the types that carry it.
- Bad, because every hand-off that moves the payload as `Box<dyn Any + Send>` today
  (`into_payload`, `record`, `fold`, `capture_classified`, `CaughtPanic::raise`) widens its
  signature, and a payload that leaves those types loses the location.

### 4. A payload that wraps its location

- Bad, because a payload's type is its contract: a caller's `downcast_ref::<&str>` and markers
  resumed through `resume_unwind` see a type they do not know.

### 5. A location bound to the payload at the catch

- Good, because the binding is to one allocation: it holds across folds, resumes and threads,
  where the payload's own allocation goes.
- Good, because only `contain` and `discard_payload` change, and a report reads the location where
  it reads the text.
- Bad, because an allocation's address is reused once it is freed: a binding outlives a payload
  freed without `discard_payload` (a raw `drop`), and the fingerprint is all that keeps a later
  payload at that address from reading it. The next `contain` that catches a payload at that
  address replaces the binding.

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
- The app's own warnings and errors (#3515) are a separate record: ADR-0403 reserves the `log`
  group for them.
