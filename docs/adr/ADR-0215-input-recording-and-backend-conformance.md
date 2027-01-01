# ADR-0215: Input is recorded as the `HostInput` stream, and backends are certified against one conformance table

- **Status:** Accepted (2026-10-13)
- **Date:** 2026-10-13
- **Superseded-by:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  for §6's script builders (§2): `Gesture` builds the sequences, and `dispatch_pointer_*` and
  `replay`'s script types are deleted.
- **Related:** [ADR-0207](ADR-0207-host-input-boundary-and-timeline.md) (the boundary and
  timeline recorded here), [ADR-0143](ADR-0143-flui-owned-input-event-vocabulary.md) (the
  vocabulary and its generated-table gate), [ADR-0090](ADR-0090-ime-pull-text-store-contract.md)
  (the text-store conformance this mirrors), [ADR-0163](ADR-0163-presentation-owned-pointer-resampling.md);
  spec [docs/plans/specs/flui-interaction/completeness/](../plans/specs/flui-interaction/completeness/design.md);
  research [trace format](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/2026-10-12-interaction-input-followups.md),
  [synthetic-first testing](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/2026-10-12-interaction-input-best-practices.md),
  [dependency selection](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/2026-10-13-interaction-dependency-selection.md).
- **Revised:** 2026-11-20 — §7 gains the recording rows and `replay_recording`: each kind the
  native journal records beside input is a row of the table, delivered through the journaled
  delivery code and replayed on the headless host
  ([ADR-0390](ADR-0390-a-page-journals-its-native-layer-as-a-native-host-does.md)).
- **Revised:** 2027-01-01: Verification names `crates/flui-native/tests/backend_conformance.rs` directly.

## Context

`flui_testing::replay::PointerScript` drives the production `GestureBinding` on a virtual clock,
but only for pointer events, through mouse-shaped constructors, and nothing records what a real
backend produced. Without recordings a gesture bug seen on a device cannot become a test, and a
backend's translation (Win32 `POINTER_INFO`, DirectManipulation viewports, AppKit, Android) is
only checked by hand. Serialising the event vocabulary directly would freeze it as a wire format
and put `serde` on the Stable contract crate.

## Decision

1. **What is recorded.** The stream of `HostInput` a runtime handles, with the non-input rows
   replay needs, in one order. `InputTap` observes `&InputRecord`, a
   `#[non_exhaustive]` enum of `Input`, `Decision`, `Deadline`, `Preferences`, `Gap` and `End` rows, which the
   runtime emits on its owner thread in the order it applied them; the writer serialises exactly
   that sequence. The tap and its registry live beside the emitting runtime in `flui-runtime`
   (`UiRuntime::input_taps`, so a headless host records what a runner does); an application
   installs one per runtime through `flui-app`'s `AppConfig::input_tap`, which re-exports
   the tap and record types. An `Input` row holds the `InputSurface`/`WindowId` it addressed
   (the window, a surface embedded in it, or a popup of it, ADR-0207 §5), `t` (the `EventTime`), the arrival
   time, the dispatch result and the `InputSequenceId` dispatch placed it in. Pointer input a
   presentation holds until its tree is committed (ADR-0048) gets its row where the runtime
   dispatches it: with the time it arrived, the event as dispatched (held moves folded into it)
   and that dispatch's sequence, ahead of the verdicts the dispatch reaches. Held input the
   runtime never dispatches (refused, folded into a later move, superseded, evicted, or dropped
   when the window hides, loses the contact or closes) gets its row where it is discarded, with
   the outcome `Queued` and no sequence; replay does not apply it, since the recorded runtime
   never delivered it (rows
   `a_pointer_held_for_the_first_commit_records_the_sequence_its_dispatch_minted`,
   `a_held_pointer_discarded_by_lifecycle_is_recorded_undelivered`). Held input is recorded
   only when a tap was registered at its arrival. The arena's
   verdicts (the decisions `GestureObserver` reports, each naming its contest's sequence) are
   recorded as `Decision` rows in the same stream, so decisions made later on deadlines, with no
   input of their own, are replayable. A `Decision` row names its member by a number the
   recording gives each member in the order it first sees it (its join), never by its type: two
   members of one type stay apart, and the type name is only an annotation. A deadline the arena
   polls is a `Deadline` row naming the contest it was polled for (pointer and sequence) and the
   member, ahead of the verdicts it made (row
   `a_polled_deadline_records_its_contest_before_its_verdicts`). A recording names
   sequences, embedded surfaces and members by value, since a reader cannot mint them; a replay
   resolves an embedded surface against the ones its host embedded in the same order, and a popup by
   the id its window mints again. The
   header holds devices, scale factors, the behavior values in effect (each window's per-kind
   gesture values, as values and never a preset's name, and the `SystemPreferences` revision
   with its values), the clocks and a major format version; replay restores the windows' scales,
   gesture values and preferences before its first row (rows
   `a_recording_replays_under_its_recorded_gesture_values`, `a_replay_starts_at_the_recorded_scale`).
   The runtime reports what a recording starts from (`UiRuntime::recording_start`), and an
   application's `InputTapFactory` is handed it for each runtime, so a runner's header holds what
   a headless host's does (row `a_factory_tap_ends_its_recording_when_the_runtime_goes_away`). Each preference revision the runtime applies while
   recording (ADR-0172: applied before the next input, seen by new sequences) is recorded as a
   `Preferences` row at its position in the stream, and replay applies it at the same position,
   so host-owned values are part of the replayed timeline (row
   `a_preference_revision_between_sequences_replays_to_the_same_decisions`).
   One writer per runtime on its owner thread; serialisation and IO run on a worker over owned
   bytes (on wasm, inline on the owner thread), with no lock shared between runtimes. The serialiser is compiled only into dev and
   tool builds; the facade's normal graph carries no test support. On wasm the writer is any
   `Write`, with no file system assumed.
   `InputTap` delivers as `GestureObserver` does. The dispatch result is committed and the owned
   row moved out before the tap runs; delivery follows dispatch with no runtime borrow held; each
   call is panic-contained, with the first failure authoritative and reported to the owner's
   diagnostics; the tap stays registered, the row that panicked is not re-delivered (the
   recording gets a `Gap { rows }` marker so a reader sees the loss) and later rows continue.
   The lost-row count is pending delivery kept apart from the records: right after the contained
   panic the runtime delivers it to the tap as an `InputRecord::Gap` row in a second contained
   call; if that call panics too, the count stays pending, grows with further losses and goes
   out before the next row, and finishing the recording offers it once more. Completeness does
   not depend on a tap that keeps failing: a recording is complete only when it ends with an
   `End` row, written at finish with the total lost-row count, after every pending `Gap` was
   delivered. If the final `Gap` or the `End` cannot be delivered, finishing returns
   `Err(RecordingError::Incomplete { lost_rows })` without retrying. Replay validates before it
   dispatches: it reads the whole recording through its `End` row (and checks it for `Gap` and
   `Redacted` rows) before handing any row to the runtime, so a stream with no `End` row (a
   failing tap, a crash, a truncated file) fails with `NonReplayable` and no input reaches the
   runtime (rows `a_panic_on_the_final_row_still_writes_its_gap`,
   `a_tap_that_fails_at_finish_reports_an_incomplete_recording`,
   `a_truncated_recording_dispatches_nothing`). Delivery to the tap is batched like the
   other owner-thread deliveries: a pass delivers only the records present when it started;
   records a tap callback admits reentrantly (by dispatching input) go to the next pass, which
   the runtime schedules as an owner-thread wake, so a tap that dispatches on every row cannot
   keep the owner loop from returning (row `a_tap_may_dispatch_reentrantly` admits recursively).
   Several taps may be registered at once, so an application's recording and a driver's
   (ADR-0288) run side by side. Each registration is offered the rows admitted after it was
   installed, in the order they were admitted, and keeps its own pending `Gap` count, lost-row
   total and `End` row: one tap's failures never reach another's recording (rows
   `each_tap_keeps_its_own_gaps_and_end_row`,
   `a_tap_installed_mid_call_records_from_the_next_row_beside_the_first`). A tap installed
   inside a callback is offered the rows admitted after it, not the rest of the running pass; a
   registration finished before the running row reached it counts that row as lost to it (row
   `a_tap_finished_by_another_before_the_running_row_reached_it_counts_that_row_lost`). A
   removed tap is retired after the callback catch under the same containment custody: a panic
   while destroying its captures is contained separately, never replaces the first failure and
   never double-panics, and the other taps still receive the next row. Registration returns a
   `#[must_use]` RAII handle bound to its own registration (its generation); its `Drop`
   unregisters only that registration, never another tap's. Registration generations are never
   reused; at the terminal value registration returns `Err(IdExhausted)` permanently instead of
   wrapping.
2. **DTO, not vocabulary.** The event vocabulary carries no `serde`. `flui_protocol::input_recording`
   holds the mirror types (`Header`, `Row` and what they nest) with pinned `#[serde(rename)]`
   spellings, plain public data a reader such as the driver reads without the runtime; unknown
   fields are skipped within a major format version, an unknown variant is an error.
   `flui-runtime` holds the conversions behind its hidden `__runtime` seam, `record_to_wire` and
   `record_from_wire` over every
   `InputRecord` variant (`Input` with its nested `HostInput`, including the accesskit
   `ActionRequest` payload, `Decision`, `Deadline`, `Preferences`, `Gap` and `End`), the header's
   pieces, and `WireError`, the typed refusal; `flui-testing` holds the writer, the reader and
   replay. Because the vocabulary is `#[non_exhaustive]`, a downstream `match` cannot be
   exhaustive, so drift is caught by a generated table of one sample per vocabulary variant and
   per record variant that must round-trip through the wire form; regeneration is gated as
   ADR-0143 §4's key tables are.
3. **Format.** JSON Lines: one header object, then one object per row, framed by `serde_json`
   and a newline. `RecordingReader<R: BufRead>` is an iterator of `Result<Record,
   RecordingError>`; `RecordingWriter<W: Write>` writes. `RecordingError::{Io, Json { line,
   source }, Version { found, supported }, UnknownVariant { line, tag }, NonReplayable { line },
   Incomplete { lost_rows }}`: an unknown variant is an error, never a skipped row; `NonReplayable` is a row
   replay cannot reproduce: item 5's redacted row or a `Gap` marker from item 1. Replay stops
   there and never dispatches later rows against a gesture state that skipped the lost input
   (row `replay_stops_at_a_gap_with_non_replayable`). `bincode` is excluded (RUSTSEC-2025-0141, refused by
   `deny.toml`); a binary encoding, if a capture size ever needs one, is `rmp-serde` behind the
   same header and reader.
4. **Two recording levels.** `PlatformInput`-level recordings are `HostInput` streams that
   `flui-runtime`, `flui-interaction` and widget tests replay. Native recordings hold the backend's plain
   `NativeReading`s (no `windows::*` or `objc2` types), with clock frequency and anchor in the
   header; their schema is declared in `flui-protocol`, which a reader without the core reads,
   and their codec is `flui-native`'s `journal`, built only in a debug build with `native-capture`,
   or with `testing`; it
   replays them through the pure decoders, so Linux CI exercises Win32 and Apple translation
   without those hosts. A window's native stream also holds its close requests with the
   handler's answer, its close with the cause, and each lock a pull-model input method held on
   the focused text store, its reads and edits with the store's answers; a replay compares every
   answer and stops at the first that differs (`flui-native`'s `ARCHITECTURE.md` has the rows).
5. **Privacy by default.** Key text, IME commit strings, accessibility action text
   (`ActionData::Value` for `SetValue` and `ReplaceSelectedText`, and any other text-carrying
   action data), window titles and device names are redacted when recorded. `--keep-text` is the
   one explicit opt-in per recording, and it covers all of them. A row whose payload was
   redacted is marked `Redacted`; replay refuses it with `RecordingError::NonReplayable { line }`
   instead of applying different text, so a redacted recording never claims to reproduce
   decisions that depended on that text. Rows: replaying a redacted assistive `SetValue` fails
   with `NonReplayable`; the same recording made with `--keep-text` replays to its decisions.
   Identifiers are pseudonymized instead: a display's persistent key becomes a counter numbered
   in order of first sight within the recording (never derived from the key, so it cannot be
   reversed), its name is replaced, and the row is marked redacted but still replays, because
   FLUI compares those keys only for equality. Any other row that carries the same key goes
   through the same per-recording map.
6. **Scripts.** `PointerScript` is built from per-device consuming builders — `TouchScript`,
   `MouseScript`, `PenScript`, `TrackpadScript`, `VirtualScript` — each converting into a
   `PointerScript` through `build() -> Result<_, ScriptError>` (and `TryFrom`), which checks
   down/up pairing: an unpaired script is an error, never a panicking conversion. The output is an owned
   `Vec<HostInput>` on virtual time with a readable text form beside its JSON Lines. Every row of
   the arena ownership table and the scroll-channel table has at least a touch and a mouse
   script. Harness finders look nodes up in the semantics tree by role and label; a "run until
   settled" step is bounded by a step limit.
7. **Backend conformance.** `assert_backend_conforms<B: BackendUnderTest>(&mut B)` in
   `flui-testing` is statically dispatched; `BackendUnderTest` has `type Reading` and
   `fn decode(&mut self, r: Self::Reading) -> impl Iterator<Item = HostInput> + use<'_, Self>`
   and is never `dyn`. Rows run through `run_table`: pointer assembly, clocks (per-device and
   per-sequence clock choice, QPC on Win32, monotonic order, counter wrap), the `Scroll` and
   `PanZoom` grammar, DnD, haptics and IME event order. Each feature adds its own rows.
   The IME rows take a field: `fn focus_text_store(&mut self, store: Rc<dyn TextStore>) ->
   TextInputPath` has no default body, and answers `Focused`, `Gap(GapEntry)` for an input
   method path FLUI has not driven through the table yet (reported as `RowOutcome::Gap`, never
   as passed) or `None` for a backend with no input method by design. A `Step::Composition`
   reading decodes into the edits the path makes of the field; one scenario (a preedit that
   grows, a picked candidate, a commit, and a cancelled composition) leaves the same text,
   composing range and caret on every path, each step as one read-write session.
   The recording rows take what the native journal (§4) records beside input:
   `fn replay_recording(&mut self, session: &[Recorded]) -> RecordingReplay` has no default
   body either. The backend delivers the session through its delivery with a journal capture
   installed, reads back what the capture recorded and replays it on the headless host; a row
   holds when the application heard every entry as the OS reported it, in order, both live and
   from the replay. For the decoders that delivery is the shared code every native host
   journals through (`owner/app_delivery.rs`, `owner/window_delivery.rs`, the platform's reads,
   the window's state), driven on the headless host with a capture of that backend. A backend
   whose delivery cannot be driven where the table runs answers `NotDriven`, which fails the row
   (`FailureKind::NotDriven`): the real Win32 and X11 windows do, since what they would deliver
   is what their OS reports, and their suites name those rows. One row each for the input
   method's composition, the lifecycle (system notices, a session end's phases, a reopen, the
   window's snapshots), the reads of the system preferences and the reads of the displays, a
   display numbered by its id so that two of one name stay two.
8. **Native injection.** [`cargo xtask device <os>-input`](https://github.com/vanyastaff/flui/blob/e8a42673ad23a2e88614940a266cd01224dcb25f/tools/xtask/src/device.rs) exists for every OS: `SendInput` and
   `InjectSyntheticPointerInput` on Windows, `CGEvent` on macOS, XCUITest on iOS, the shell's
   `input` and `uinput` commands on Android, uinput/libei on Linux, WebDriver BiDi on the web.
   Android does not use instrumentation: an event injected through `Instrumentation` or
   `UiAutomation` enters the input dispatcher after `InputReader`, so it never carries the device
   classification, motion ranges, tool type and hover the backend translates, and it needs a test
   APK and runner. `input` reaches the system's virtual touchscreen, stylus, mouse and keyboard;
   `uinput` creates a kernel device the real `InputReader` reads (a pen with pressure, tilt and
   hover, a touchpad in pointer mode), which is what certifying the translation needs. It certifies translation (native
   input in, expected `HostInput` out), needs an interactive desktop, and its result is quoted in
   the PR. Paths no injector reaches — the Windows precision touchpad through DirectManipulation
   and macOS trackpad gestures — are certified only by recordings taken on hardware.

## Consequences and verification

A device bug becomes a checked-in recording; a new backend proves itself against one table; the
vocabulary evolves without a wire freeze, at the cost of a DTO layer kept in step by its gate.

- `every_vocabulary_variant_round_trips_through_the_recording_dto` over the generated table.
- `a_recording_replays_to_the_decisions_it_recorded`, which compares the replayed `Decision` rows
  with the recorded ones, and
  `an_unknown_variant_is_a_typed_error_not_a_skipped_row` in `flui-testing`.
- `recordings_redact_text_titles_and_device_names_by_default`, and
  `an_assistive_set_value_on_a_password_field_records_no_plaintext`.
- `InputTap` delivery rows: `a_tap_may_dispatch_reentrantly`,
  `a_tap_installed_mid_call_records_from_the_next_row_beside_the_first` (including dropping the
  first tap's handle, which leaves the second registered), `each_tap_keeps_its_own_gaps_and_end_row`,
  `a_tap_finished_by_another_before_the_running_row_reached_it_counts_that_row_lost`,
  `a_panicking_tap_is_contained_and_the_first_failure_kept` (the next row is still recorded after a `Gap` marker), `tap_registration_refuses_at_generation_exhaustion`, `a_failing_tap_keeps_its_losses_and_retires_contained_beside_a_tap_it_installed`, and
  `releasing_the_owner_during_a_tap_call_finishes_cleanly`.
- `a_script_with_an_unpaired_down_fails_to_build`; rows "double click within one frame",
  "N events in one frame" and "an event between vsyncs".
- `flui-native` native codec rows: `win32_pointer_info_recordings_decode_to_their_host_input`
  and the per-OS equivalents, run on Linux CI over pure decoders.
- `assert_backend_conforms` runs in CI for the headless backend and for the shared decoders
  each of Win32, AppKit, UIKit, Android and the web feeds, with that backend's clock shape,
  contact kinds and availability table (`crates/flui-native/tests/backend_conformance.rs`); each row also fails against a backend broken for it
  (`each_conformance_row_fails_against_a_broken_backend`). The IME rows drive each input method
  path's client through `flui_native::text::conformance`, and every backend either holds them or
  names its gap (`each_input_method_path_holds_the_ime_rows_or_names_its_gap`). The recording
  rows hold for every decoder and the headless backend
  (`each_backend_s_recordings_replay_on_the_headless_host`), each failing against a backend that
  installs its capture late, journals redacted or leaves a reopen undelivered. The OS translation in front of the
  decoders runs on a native host or device only, as do all [`xtask device` checks](https://github.com/vanyastaff/flui/blob/e8a42673ad23a2e88614940a266cd01224dcb25f/tools/xtask/src/device.rs).

## Alternatives rejected

- **`serde` on the vocabulary.** Freezes the Stable contract crate's types as a wire format.
- **`libinput record`-style raw OS capture as the only level.** Replay then needs the kernel
  device; FLUI keeps raw decoding to its own native level and records after translation.
- **Flutter's `PointerEventRecord`.** In memory only, no version, wall-clock replay.
- **`postcard`.** Not self-describing; a reader cannot skip an unknown field.
- **Mouse-shaped convenience helpers (Masonry), with touch only through raw events.** Touch, pen
  and trackpad scripts would stay second-class; the per-device builders follow Compose's
  modality injection scopes.
