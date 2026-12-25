# ADR-0241: A driver trace is a versioned JSONL directory that embeds the input recordings

- **Status:** Accepted (2026-10-20)
- **Date:** 2026-10-17
- **Superseded-by:** [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)
  for the name `record.start` in the Consequences only: the method is `recording.start`;
  [ADR-0497](ADR-0497-the-app-writes-a-locator-for-an-element-and-a-trace-holds-one-beside-the-handle-an-act-is-aimed-at.md)
  for the clause of §7 on an element named by a handle of the recorded run only: the test finds it by the locator the trace holds beside the handle.
- **Related:** [ADR-0215](ADR-0215-input-recording-and-backend-conformance.md) (the input
  recording it embeds; its privacy rule and completeness rule are reused),
  [ADR-0238](ADR-0238-flui-driver-protocol.md),
  [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) (§11: the recording a
  trace holds, its input layer and its native streams)
- **Revised:** 2026-12-23 (§5: a reader refuses every version but its own; §2: the header names the main window, a command's row holds the locators of what it is aimed at by handle, and a failure says whether another run refused the command; §1: the recordings are of the UI runtime that hosts that window, and there are none where the app has no window; §7: the reading of the tree an act was asked for with is no part of the test), 2026-12-24 (§2, §6: a trace names no seed, which nothing wrote; §1 to §4: a command's rows hold what its window showed before and after it, so a person or an agent reads what went wrong without the app; §4: what an operation takes or is given is replaced), 2026-12-25 (§6: tree revisions are not compared)
- **Spec:** [flui-driver](../plans/specs/flui-driver/design.md), "Trace"

## Context

A person replays a session, an agent's run must be reviewable, and a failed CI scenario must be
reproducible. ADR-0215 records the input stream an app applied, and the native recording codec
records what an OS delivered. Neither records the driver commands, what was expected, or the
evidence. Playwright's `trace.zip` shows the value of keeping locators, an action log and
before/after snapshots per action. The repository already standardized on JSON Lines with a
versioned header (ADR-0215 §3).

## Decision

1. A trace is a directory `<name>.flui-trace/` with:
   - `trace.jsonl`;
   - `input.jsonl`, an ADR-0215 recording verbatim of the UI runtime that hosts the window the header
     names, when recorded;
   - `native/<n>.jsonl`, one native recording per stream the backend journals (ADR-0288 §11),
     in the native recording codec, with `native/index.json` naming each file's backend and
     stream, when captured;
   - `evidence/<sha256>.png` and `evidence/<sha256>.json`, captures and the trees of a window's elements,
     each named by the hash of what is in the file, so a window that did not change costs nothing.

   `flui drive trace pack` zips it for transport; readers accept both.
2. `trace.jsonl` opens with a header:
   `{"flui_trace": 2, "protocol", "target": {kind, backend, os, app, profile}, "window": {id, width, height, scale}, "isolation", "fidelity": {positions: "exact" | "order"}, "started_unix_ms", "privacy"}`.
   Rows are tagged objects:
   - `command{seq, t_ms, method, params, locators?, shown?}`, with params as the caller wrote them, locators
     included, and `locators` the ones the app wrote for the elements the params aim at by handle, by their
     place there (ADR-0497 §3);
   - `result{seq, t_ms, ok | error, evidence[], withheld?, shown?}`, `withheld` counting the captures the
     trace left out (item 4) and `error` being `{code | failure, another_run?, message}`: the wire's code, or the
     name of the driver's own failure (`interrupted_by_user`, `lane`, `expectation`), and whether another
     run of the app refused the command unlooked at, which is then no step of the trace (ADR-0502 §3);
   - `event{t_ms, name, params}`;
   - `gap{rows, reason}`;
   - `end{}`.

   Unknown fields are ignored and an unknown row tag is an error, as in ADR-0215.

   `shown` is `{window, tree?, picture?}`: the elements a window published (the answer of `window.snapshot`)
   and its pixels, each an evidence file. The driver reads them around the commands whose effect a reader
   asks about, and the readings are no rows:
   - before a command that acts, unless the last look found the same elements and pixels;
   - after a command that acts, one that waits, and one that failed. A reading that succeeded holds what it
     found.

   The window is the one the command names, after an act the one of the element it found where it names
   none, else the trace's, else the app's first. So an act that names no window may be shown before in one
   window and after in another. A tree is read up to 4096 elements and says that it is `truncated`: a window
   of many elements does not pass what a connection takes, though one of much text may
   ([gaps](../gaps.md#a-trace-of-a-session-leaves-out-what-did-not-go-through-its-driver)). The app has two
   seconds for each part. One that it does not give is left out and the window still named, so that a reader
   does not take the look before for this one. So it is after a command that the app left unanswered, or
   whose wait was interrupted: the app is not asked, and what it did of the command is not known. One the
   budget has no room for is a `gap`. The driver takes them, and not the caller, so a trace of a run that
   nobody expected to fail has them.
3. A trace is complete only when it ends with `end`. A writer that fails mid-run leaves an
   incomplete trace that readers report as incomplete. A full disk fails the write and never
   rewrites earlier rows. Evidence over the trace's budget (default 256 MiB), or that could not be read or
   written, becomes a `gap` row,
   and events lost before the trace took them become a `gap` row and a `gap` in each recording
   file they may have touched.
4. Privacy follows ADR-0215 §5: unless the session sets `keep_text`, recorded in the header, a
   trace holds no text the app showed or was given, the text matches the caller wrote aside, which
   a replay resolves again.
   - A value is read along the protocol's own schema of its method or event. A string the schema
     closes (a word of the vocabulary, a handle, a pattern) is kept, and so is free text the
     protocol itself writes, field by field; free text of the app or the person, and all the schema
     does not describe, numbers included, become the redaction mark. A text match is the caller's
     only where the schema has one. A command whose parameters its method does not read is refused
     by the app, so nothing says what they hold: every value in it is replaced, and the name of a
     field the method does not have, which can be the text itself.
   - The numbers in an inspected node's fields (`inspect.render_tree`, `inspect.widget_tree`,
     `inspect.layer_tree`) are replaced, whatever they measure: the offset of a password field's
     caret says how long the password is, and a view's number, colour or duration is what the app
     shows. Where and how large a node is stays (its `rect`, and of a render object where the window
     shows it, how opaque and in which place of the paint order).
   - What an operation takes or is given ([ADR-0526](ADR-0526-an-agent-does-an-operation-with-some-fields-of-its-intent-set-otherwise.md)
     §6) is replaced whole, numbers and flags too: a node's `forms`, the arguments a refusal echoes, and the values of the
     `arguments` of a call, whose names stay as the label of the command does.
   - A key is named by the character it types, so a key or a chord that may have typed one is
     replaced; a key that types nothing (`Enter`) and a shortcut (`Control+a`) are kept. The caret
     of a composition counts its characters, so it goes with the text. What stays is that a key was
     pressed: text typed key by key leaves one mark for each key, which tells its length, where
     `element.type_text` leaves one mark for the whole.
   - A capture shows the app's text, so it is taken, compared and not kept: the command's result
     carries `withheld`, how many it left out. `keep_captures` keeps the captures alone, for an
     app whose screen shows nothing to withhold while what is typed into it is. A picture of `shown`
     is kept by the same rule, and not counted in `withheld`, since no command took it.
   - A tree of `shown` is redacted before it is named, so its name says nothing of a text it left out. Its
     elements keep where they are and how large, as an inspected node does, and the width of a label says
     about how long its text is.
   - Captures cover the target's windows only.
5. The format version is `flui_trace`, 2 since a handle is written as its place (ADR-0238 §4). A change
   that is not additive bumps it and names its ADR. A reader reads the version it writes and refuses
   every other with the version it found: before the first release a trace is recorded again, not
   carried over.
6. A replay re-issues commands and compares results modulo frame ids, tree revisions (how many trees
   the window had published is the run's own) and times, which are the
   fields the wire ends with a unit of time (ADR-0403 §4).
   - The names a run mints are paired by first appearance: handles, and the numbers of recordings
     and subscriptions, in the stop that names one and in what `session.holds` lists. A stop of a
     hold no command of the trace started ends the replay, refused at that row: its number may be
     another hold's in the replay. A recording, a subscription or a perf span from before the
     trace changes nothing in the app and is not compared; a key, a button or a clock's rate held
     since then does, and shows as a divergence, as does a `perf.start` the app refused because a
     span from before the trace was running.
   - It compares where things were (an input's position, an element's or a render object's
     rectangle) only when the header's `fidelity.positions` is `exact`, and otherwise only order and
     kinds. A failure is compared by its code or its name, never by its message. Events, captures,
     the environment a recording starts in, and what a recording or a perf span measured are not
     compared.
   - It refuses a target whose window size differs from the header's, and it never sends redacted
     text: a redacted row ends the replay, refused at that row. A command the trace holds no answer
     to is sent and ends it too, since the app may be anywhere after it.
   - It matches only a complete trace that holds a command, each sent, answered and equal. It counts
     the redacted texts it could not compare, and the difference it reports is redacted as the
     trace is.

7. Codegen emits a Rust test that claims what the trace shows and nothing more.
   - The test is a scenario of the testing kit (ADR-0400 §1), `fn name<C: Connection>(t: &mut Tester<C>)`,
     run in the app a `Launch` starts, or in the test's own process on the view a function answers. What
     the `Tester` has no verb for is sent as recorded, by its name. A command that is not done to a window
     and a sequence of raw input that asks for its path have no place in a scenario, and are comments.
   - A command that succeeded and a check that held become statements. A check is asserted: a wait
     by the matcher that asks the same or by its recorded condition and its end, a wait for the app to
     settle or for frames by its end, an accessibility audit by its verdict. Any other call that
     repeats (ADR-0421 §4) is left out, since the test reads what it asserts, and so is the reading of
     the tree an act was asked for with (`snapshot`).
   - Anything else is a `// not generated:` comment with its reason, counted in the file's header:
     a command that failed or was not answered and a check that did not hold (each quoting the
     statement it would be when that is one line), text the trace redacted, an element or a second
     window named by a handle of the recorded run, the stop of what the test does not start,
     parameters too deep for `serde_json::json!` or with a field this protocol does not have.
   - The header also says how many commands went through the operating system's input in the trace
     without the test asking for it, how many prefer it, which go to the app itself with no lane,
     and how many require it, for which the test needs a lane. A test in its own process has no such
     input: a command that requires it is a comment, and any other goes to the app itself.
   - What a trace holds reaches the test only inside a literal or, escaped, inside a comment: a
     trace may come from elsewhere, and none of its text becomes code.
   - Neither codegen nor a replay reads raw coordinates when a locator is present.

## Consequences

- The native-recording goldens are produced by `record.start{native}` instead of
  `FLUI_NATIVE_RECORDING_BLESS`, and the hold tests read them unchanged.
- The inspector's trace player, `flui drive trace show` and `flui drive trace replay` share the reader.
- `flui drive trace show` tells a trace in text: a line for each command that acted, checked or failed, and
  of one step the elements before it and the lines of those it changed. An agent that is given a failed run
  reads that: eleven commands in the gallery are 475 bytes, and 16 KB of rows.
- A trace asks the app for a window's elements twice an act and, where it keeps captures, for its picture
  twice: in a headless counter an act takes 1.4 ms with a trace and 0.85 ms without. What is looked at shares
  the evidence budget with the captures the caller takes.

## Alternatives considered

- **Playwright-style single zip.** Rejected as the working form: a directory diffs in review, and
  appends are crash-safe. The zip is kept for transport.
- **Binary (`rmp-serde`).** Rejected for the same reasons as ADR-0215 §3. Evidence blobs are
  already binary files.

## Verification

The driver crate's `trace` and `trace_bounds` tests:

- the header and row golden;
- an incomplete trace detected;
- the budget producing a `gap`, and lost events a `gap` in every recording file;
- a passing run that keeps no trace removing only what the trace made, and saying what it could
  not remove (`a_passing_run_removes_only_what_its_trace_made`,
  `a_trace_that_cannot_be_removed_is_reported`), and no evidence written through a link
  (`evidence_is_never_written_through_a_link`).

Every free string of the protocol stands on one side of the redaction's rule
(`trace::every_text_field_of_the_wire_is_redacted_or_named_as_kept`). Its `trace_privacy` tests
hold keys and captures
(`a_key_that_types_a_character_is_redacted_and_a_named_key_is_kept`,
`a_redacted_trace_keeps_no_capture_unless_asked`), what an audit quotes
(`what_an_audit_says_of_a_text_is_redacted_with_it`), a call the app does not read
(`text_put_where_the_protocol_has_none_is_redacted`), an inspected node's numbers
(`a_number_an_inspected_node_reports_is_redacted`) and a composition's caret
(`a_compositions_caret_goes_with_its_text`).

Its `trace_shown` tests hold what `shown` says and when
(`a_step_holds_the_window_before_and_after_it`, `a_command_that_failed_holds_the_window_it_failed_in`,
`an_app_that_moved_on_by_itself_is_shown_as_the_act_found_it`,
`a_look_the_app_refuses_is_not_taken_for_the_last_one`, `an_app_that_hangs_is_not_looked_at_after`,
`a_command_in_another_window_is_shown_there`, `a_look_past_the_budget_is_a_gap`,
`a_tree_is_named_after_its_text_is_redacted`), its `trace_words` tests how a command reads, and
`flui-cli`'s `cli_drive_trace_show` tests what is printed of a trace.

Its `trace` and `trace_replay` tests: a replay of a recorded headless session reporting no
divergence and a deliberately changed app diverging at the expected `seq`; a replay refusing a
redacted row; a trace cut short, unanswered or empty never matching
(`a_trace_cut_short_unanswered_or_empty_never_matches_its_replay`,
`a_replay_stops_at_a_command_that_was_never_answered`); the run's own numbers
(`a_replay_sends_its_own_number_of_a_recording_and_a_subscription`,
`a_replay_stops_nothing_the_trace_did_not_start`,
`a_replay_stops_no_perf_span_the_trace_did_not_start`,
`a_replay_sees_a_hold_the_app_did_not_let_go`,
`a_replay_compares_a_hold_from_before_the_trace_only_when_it_changes_the_app`), its times and
measures (`a_replay_compares_no_time_of_the_run`,
`a_replay_compares_no_measure_of_a_perf_span`) and failures
(`a_replay_tells_the_drivers_own_failures_apart`); a report without the app's text
(`a_replay_of_a_redacted_trace_reports_no_text`).

Its `trace_codegen` tests: codegen output compiling and passing
(`codegen_writes_the_checked_in_test_from_a_trace`), and each rule of item 7
(`codegen_writes_no_statement_the_trace_does_not_bear_out`, `codegen_asserts_every_wait_it_writes`,
`codegen_asserts_every_check_that_held`, `codegen_stops_what_the_test_started`,
`codegen_stops_the_perf_span_the_test_started`, `codegen_names_no_answer_the_test_does_not_use`,
`codegen_does_not_type_what_a_trace_redacted`, `codegen_sends_no_handle_of_the_recorded_run`,
`codegen_marks_a_call_nested_deeper_than_the_macro_takes`,
`a_generated_test_says_when_input_goes_through_the_system`,
`a_traces_text_never_becomes_code_of_the_test`).
