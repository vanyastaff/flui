# ADR-0401: `flui run` serves its reload at an endpoint the session file names

- **Status:** Accepted (2026-11-24)
- **Date:** 2026-11-24
- **Superseded-by:** [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md)
  for the method name `run.reload` and the tier name `session` (§1) and the tool name
  `flui_reload` (§4) only: the method is `app.reload`, its tier is named `control`, and its
  tool is named for it; §3's `run.reload` event of `flui run --json` keeps its name;
  [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) §4 for what
  becomes of the reload of a client that goes (§2) only.
- **Related:** [ADR-0238](ADR-0238-flui-driver-protocol.md) (the method table and its
  conversation), [ADR-0239](ADR-0239-every-debug-app-hosts-the-driver-agent.md) (the session
  `flui run --agent` writes), [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md)
  §8 (who may call what), [ADR-0393](ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)
  (the tiers and the report of §5), [ADR-0395](ADR-0395-a-rebuild-is-shown-over-the-app-it-will-replace.md)
  (the build's diagnostics)

## Context and problem statement

An agent that edits an application's sources through `flui mcp` has no way to make the edit
run. `flui run --agent` rebuilds on each save, but the agent learns nothing of the rebuild: not
when it ended, not whether it failed, not the compiler's errors. Its only signal is the app's
endpoint, which a process restart closes.

| Fact | Where it shows |
|---|---|
| `flui mcp` reaches the app at the endpoint `target/flui-agent.json` names, with its token | ADR-0239; `flui-cli`'s `agent::Credentials` |
| The app cannot rebuild itself, and a process restart ends every connection to it | `flui-cli`'s `commands::run`, `ProcessRestart` |
| `flui run` already reads cargo's errors for a desktop build (`Diagnostics`, at most 8) | ADR-0395 §2; `build::util::cargo_messages` |
| Each reload strategy wrote its own `run.reload` event (`{"kind": …, "ok": …}`), with no errors and no time | `commands::run`, before this record |
| An observer may call only what leaves the app as it was | ADR-0288 §8, ADR-0395 §1; `ClientRole::may_call` |
| `flutter run --machine` serves `app.restart {appId, fullRestart}` itself, the process that started the app; a request made before the first compile waits for it, and one reload runs at a time | `flutter/flutter@3.50.1`, `packages/flutter_tools/lib/src/commands/daemon.dart:840`, `:1085-1120` |

Which process answers a reload, how does a client find it, and what does it answer?

## Decision drivers

- The answer outlives the process the reload replaces.
- One report of a reload, whatever started it (a save, `r`, `R`, a call), so the terminal, `--json`
  and a client never disagree.
- The rule over who may call what is the protocol's, read the same at every endpoint.
- No second builder racing `flui run` on the target directory.
- The endpoint is as private as the app's: same token, same file, same local transport.

## Considered options

1. `flui run` serves `run.reload` at a run endpoint of its own, named in the session file (chosen).
2. The app relays `run.reload` to `flui run` over a supervisor connection.
3. `flui mcp` builds and restarts the app itself.
4. A request file `flui run` watches, answered by its `--json` events.

## Decision

§1. **`run.reload` is the supervisor's.** `ServedBy` gains `Supervisor`: the tool that started
the app and rebuilds it. Protocol 0.31 adds `run.reload { at_least? }`, served by the supervisor,
effect `destructive` (a restart loses the app's state), tier `session`. `at_least` is the
cheapest `ReloadTier` (`reassemble`, `restart`, `process_restart`) the reload may apply; absent,
the run places it. The answer is a `ReloadReport { outcome, elapsed_ms, reason?, fallback? }`,
its outcome
`applied { tier, behind?, kept? }` (with the view types a reassemble left on an earlier build's code,
protocol 0.38, and the changed bodies state the app keeps runs as they were, protocol 0.39, both
ADR-0394 §4), `unchanged` or `failed(Diagnostics)`, and its reason the `ReloadReason`
ADR-0393 §5 prints (protocol 0.35). Its fallback is the `ProcessFallback` that says why the run
replaced the process after it handed the running app a build the app did not apply in its process
(protocol 0.42): no outcome in time, settings a restart left, a failed restart, the agent's
connection gone, or an outcome the tool does not know. No agent serves the method, and
`flui-driver` refuses it `not_supported`, naming the run endpoint. The supervisor also serves
`app.process` (protocol 0.47), effect `read_only`, tier `control`: the process the run started
last, as a `ProcessState { running, code?, signal?, stderr,
dropped }` whose `stderr` holds the
last 100 lines of the process's standard error, each cut at 1 KiB (a line over 64 KiB counts as
one line per 64 KiB piece), with `dropped` counting the
older ones. It answers after the app crashed and its own endpoint is gone. The run marks the exit
once it read the app's output to its end, or 2 s after the exit when a process the app left
behind holds the pipe open, so the panic the app printed is in the tail its exit comes with.

§2. **The run endpoint.** A `flui run --agent` that rebuilds on saves (a desktop application,
an Android device or a browser, with hot reload and without `--release`) binds a fresh private
endpoint (a socket in a `0700` directory, or a pipe whose DACL grants the current user) and only
then rewrites the session file with its address as `run`, before `run.agent.ready` reports it
as `run`, so neither the file nor the event names an endpoint nobody serves. A run that does not
rebuild on saves names none. The conversation is ADR-0238 §2's: a hello with the session's
token, compared by `launch::same_token`, answered by a hello that names no app and lists the
methods the role may call (`app.process` only from a run that starts the app's process on this
machine; a device or a page answers it `not_supported`); then requests. One thread serves every client, polling, and holds:

- every client that presents the token, a driver or an observer: who drives is the app's seat
  (ADR-0288 §8), and the run holds no second one. A seat in each process could be held by two
  clients, each refused at the other's endpoint, and a Windows pipe a client dropped keeps its
  seat until the run writes to it;
- `ClientRole::may_call`, moved into `flui-protocol` with the token comparison and
  `ServerLine::malformed`, so that the app's agent and the run endpoint read one rule: an
  observer's reload is refused `not_driver`, and a line that is not a request is answered by the
  id it carries;
- at most 8 clients, each with at most one reload waiting, and a second request on that
  connection refused `busy`, retry `soon`; at most 8 reloads untaken by the loop, a reload whose
  client went among them, and one past them refused `busy`;
- every reload handed to the loop is answered: with its report, or `shutting_down` when the loop
  drops it unanswered (the run ended, or the step failed), which says `may_have_run` once the loop
  had taken it. One a client sent before the run ended that the loop never took is answered so too.
  A reload whose client went, or withdrew it, before the loop took it is not made, and one the loop
  had goes on (ADR-0421 §4).

§3. **One report.** Every step of the loop that builds returns a `Reloaded`, and the loop
writes one `ReloadReport` from it: the `run.reload` event, timed from the moment the loop took what
started the reload (a save, a key, a call; a call that waited behind a build is timed from when
the loop took it), and the answer of the request that started it. A strategy that reads cargo's
messages fills `failed` with its diagnostics; one that does not reports none. The tier is what the run
applied: `process_restart` for a new process (in a browser, a reloaded page), `reassemble` for
an image the running process reassembled to, `restart` for one it restarted in the process
(ADR-0394). The process restart restarts nothing in the process, so there `at_least: restart` is
applied as `process_restart` (ADR-0393 §2), and a request at `restart` or above takes `R`'s path:
the app stops, then builds. A failed build
leaves the running app as it was unless the reload stopped it first: a restart does, and on
Windows and Android every rebuild does. A build that succeeded and is the one the app runs is
`unchanged`: the desktop process restart starts the executable cargo wrote (with the library
path `cargo run` sets, not its `CARGO_*` variables, `[env]` or runner) and starts it again only
when cargo built it anew or the file changed since the app started, so a save and a call for the
same edit restart the app once. On Windows the app stops before every build, so there no reload
is `unchanged`. Protocol 0.34 adds the outcome as a break `BREAKING` lists: `Reloaded` has no
fallback an older client could read it with.

§4. **The run through `flui mcp`.** The tool `app_reload` (protocol 0.43 named `run.reload`
`app.reload`) connects to the run endpoint for its call and closes the connection after it, as
`flui drive app reload` does: a run restarts the app, ends and is started anew between two calls,
and a connection kept from the one before would have to be asked each time whether it still
stands. It waits up to 600 s: a build whose dependencies changed takes minutes. A session without
`run` answers `not_supported`. The method is destructive, so it does not repeat, and a call that
timed out or whose connection broke is not sent again (ADR-0421 §4). The tool `app_process` calls
`app.process` the same way.

### Consequences

- Good: an agent edits, reloads and reads the compiler's errors in one call, and the answer
  survives the restart.
- Good: the terminal, `--json` and `flui_reload` read one report; ADR-0393 §5's report gains its
  reason and the process's outcome as fields of it.
- Good: a later supervisor method is a row of the table and a branch of one dispatcher.
- Bad: the `run.reload` event's shape changed: a reader of `kind` and `ok` reads `outcome`.
- Bad: a second server of the protocol's conversation, in `flui-cli`, beside `flui-runtime`'s.
- Bad: the Android and browser runs answer a failed build without its errors
  ([gaps](../gaps.md#accepted-adr-sections-not-built-yet)).
- Bad: an agent with the session's token reloads the app whoever drives it: the run admits it
  where the app's seat would refuse it.
- Bad: a Windows named pipe has no shutdown, so a client's reader ends only when the run closes
  its end, as for the app's endpoint.

### Confirmation

- `flui-protocol`'s schema goldens `protocol-0.31.json` (the method, its types and
  `supervisor`), `protocol-0.34.json` (`unchanged`), `protocol-0.35.json` (`ReloadReason`) and
  `protocol-0.42.json` (`ProcessFallback`),
  with `a_reload_report_spells_its_reason_and_reads_a_newer_one`,
  `a_reload_report_names_why_it_replaced_the_process`,
  and `only_these_rows_change_the_app`.
- `flui-cli`'s `a_reload_reaches_the_loop_and_its_client_reads_the_report`,
  `a_reload_the_run_drops_is_answered_shutting_down`,
  `the_endpoint_refuses_what_it_may_not_run_before_the_loop_sees_it`,
  `a_second_reload_on_one_connection_is_busy_until_the_first_is_answered`,
  `the_hello_lists_the_reload_to_a_driver_alone`, `a_broken_request_is_answered_by_its_id` and
  `the_loop_holds_a_bounded_number_of_reloads` (§2);
  `a_reload_is_asked_of_the_run_that_builds_the_app`,
  `a_reload_goes_to_the_run_the_session_file_names` and
  `a_call_after_the_end_was_not_sent` (§4);
  `the_cause_of_a_fallback_restart_reaches_the_report` (§1, `fallback`).
- `an_agent_reloads_the_app_through_the_run_that_started_it`, end to end: `flui run --agent`
  names the endpoint in the file and in `run.agent.ready`; an `app_reload` of the build the app
  runs is `unchanged` and leaves it running, with the report the `run.reload` event carries,
  timed within the call; a save restarts the app once, on the executable its build wrote (no
  `cargo run` names the package to it) with the build's `deps` on its library path, and a
  `app_reload` after it is `unchanged`; an executable changed since the app started, and an
  app that exited, are started again; the first call that acts after a restart reaches the new
  app; a broken build answers its compiler error; a restart stops the app before it builds; and
  an unknown tier is refused. `the_app_searches_the_libraries_cargo_run_would` and
  `an_example_runs_from_below_its_profile_output` hold the library path `cargo run` sets.
  `a_restart_replaces_the_running_build_only_with_one_that_succeeded` reads the report a save
  writes, and `an_agent_reads_and_taps_the_app_run_with_agent_through_mcp` that a run with
  `--no-hot-reload` names no run endpoint.
- `flui-runtime`'s `an_observer_may_call_what_reads_or_annotates_and_nothing_else`, through the
  moved `ClientRole::may_call`.

## Pros and cons of the options

### 1. A run endpoint (chosen)

- Good: the process that builds answers, and its connection outlives the app's.
- Good: the same conversation, token and file: `flui mcp`'s client is the app's.
- Bad: a second server of the conversation, small but its own (§2's bounds and refusals).

### 2. The app relays to the supervisor

- Good: one endpoint for a client.
- Bad: a process restart ends the connection that carries the answer; the app would hold a
  request for a peer that kills it.
- Bad: the app's agent gains a third role and a routing rule.

### 3. `flui mcp` builds

- Good: no new endpoint.
- Bad: two builders on one target directory, and `flui run`'s watcher rebuilds the same save
  again; the restart would be `flui mcp`'s, with no process of its own to restart.

### 4. A request file

- Good: no protocol change.
- Bad: no answer channel: a client parses another process's stdout, which `flui mcp` does not
  hold, and races other writers of the file.
