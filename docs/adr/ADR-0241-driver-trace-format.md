# ADR-0241: A driver trace is a versioned JSONL directory that embeds the input recordings

- **Status:** Accepted (2026-10-20)
- **Date:** 2026-10-17
- **Superseded-by:** [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)
  for the name `record.start` in the Consequences only: the method is `recording.start`.
- **Related:** [ADR-0215](ADR-0215-input-recording-and-backend-conformance.md) (the input
  recording it embeds; its privacy rule and completeness rule are reused),
  [ADR-0238](ADR-0238-flui-driver-protocol.md),
  [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) (§11: the recording a
  trace holds, its input layer and its native streams)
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
   - `input.jsonl`, an ADR-0215 recording verbatim, when recorded;
   - `native/<n>.jsonl`, one native recording per stream the backend journals (ADR-0288 §11),
     in the native recording codec, with `native/index.json` naming each file's backend and
     stream, when captured;
   - `evidence/<sha256>.<ext>`, content-addressed captures and tree snapshots.

   `flui drive trace pack` zips it for transport; readers accept both.
2. `trace.jsonl` opens with a header:
   `{"flui_trace": 1, "protocol", "target": {kind, backend, os, app, profile}, "window": {width, height, scale}, "isolation", "fidelity": {positions: "exact" | "order"}, "seed"?, "started_unix_ms", "privacy"}`.
   Rows are tagged objects:
   - `command{seq, t_ms, method, params}`, with params as the caller wrote them, locators included;
   - `result{seq, t_ms, ok | error, evidence[]}`;
   - `event{t_ms, name, params}`;
   - `gap{rows, reason}`;
   - `end{}`.

   Unknown fields are ignored and an unknown row tag is an error, as in ADR-0215.
3. A trace is complete only when it ends with `end`. A writer that fails mid-run leaves an
   incomplete trace that readers report as incomplete. A full disk fails the write and never
   rewrites earlier rows. Evidence over the trace's budget (default 256 MiB) becomes a `gap` row,
   and events lost before the trace took them become a `gap` row and a `gap` in each recording
   file they may have touched.
4. Privacy follows ADR-0215 §5: unless the session sets `keep_text`, recorded in the header, a
   trace holds no text the app showed or was given, the text matches the caller wrote aside, which
   a replay resolves again.
   - Typed text and the text-bearing fields of commands, results and events are replaced by the
     redaction mark. A key is named by the character it types, so a key or a chord that may have
     typed one is replaced too; a key that types nothing (`Enter`) and a shortcut (`Control+a`)
     are kept.
   - A capture shows the app's text, so it is taken, compared and not kept: the command's result
     carries `withheld`, how many it left out. `keep_captures` keeps the captures alone, for an
     app whose screen shows nothing to withhold while what is typed into it is.
   - Captures cover the target's windows only.
5. The format version is `flui_trace`. A change that is not additive bumps it and names its ADR. A
   reader refuses a newer major version with the version it found.
6. A replay re-issues commands and compares results modulo volatile fields (handles renumbered by
   first appearance, times, frame ids). It compares input positions only when the header's
   `fidelity.positions` is `exact`, and otherwise only order and kinds. It refuses a target whose
   window size differs from the header's, and it never sends redacted text: a redacted row ends
   the replay, refused at that row. It matches only a complete trace that holds a command, each
   sent, answered and equal, and it counts the redacted texts it could not compare. An
   exploration trace carries its `seed`.
7. Codegen emits a Rust test that claims what the trace shows and nothing more.
   - A command that succeeded and a wait that was met become statements, and every wait asserts:
     the `expect` that sends it, or the recorded condition with its end checked.
   - Anything else is a `// not generated:` comment with its reason, counted in the file's header:
     a command that failed or was not answered and a wait that was not met (each quoting the
     statement it would be), text the trace redacted, an element or a second window named by a
     handle of the recorded run.
   - What a trace holds reaches the test only inside a literal or, escaped, inside a comment: a
     trace may come from elsewhere, and none of its text becomes code.
   - Neither codegen nor a replay reads raw coordinates when a locator is present.

## Consequences

- The native-recording goldens are produced by `record.start{native}` instead of
  `FLUI_NATIVE_RECORDING_BLESS`, and the hold tests read them unchanged.
- The inspector's trace player and `flui drive trace replay` share the reader.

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
- redaction by default, of keys and captures too
  (`a_key_that_types_a_character_is_redacted_and_a_named_key_is_kept`,
  `a_redacted_trace_keeps_no_capture_unless_asked`), and a replay refusing a redacted row;
- a passing run that keeps no trace removing only what the trace made
  (`a_passing_run_removes_only_what_its_trace_made`);
- replay of a recorded headless session reporting no divergence, a deliberately changed app
  diverging at the expected `seq`, and a trace cut short, unanswered or empty never matching
  (`a_trace_cut_short_unanswered_or_empty_never_matches_its_replay`).

Its `trace_codegen` tests: codegen output compiling and passing
(`codegen_writes_the_checked_in_test_from_a_trace`), and each rule of item 7
(`codegen_writes_no_statement_the_trace_does_not_bear_out`, `codegen_asserts_every_wait_it_writes`,
`codegen_does_not_type_what_a_trace_redacted`, `codegen_sends_no_handle_of_the_recorded_run`,
`a_traces_text_never_becomes_code_of_the_test`).
