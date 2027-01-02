# ADR-0421: A window's runtime owns every hold a development client leaves, under the client's lease, and a front end keeps no record of it

- **Status:** Accepted (2026-12-08)
- **Date:** 2026-12-08
- **Revised:** 2026-12-31 (§9: `session.attach` is no tool, so `attach` is granted to nobody, and `os` waits for a server that has a lane)
- **Revised:** 2026-12-30 (§4, §7: what a call after a wait brings about is not missed, since the app says that the wait is queued; a wait no window queues is refused within `reply_timeout`)
- **Revised:** 2026-12-30 (§9: the authority `references` of [ADR-0610](ADR-0610-what-a-test-run-would-change-waits-in-one-store-and-is-taken-as-it-was-seen.md) §6, held by what the adapter lists since its rows open no connection)
- **Revised:** 2026-12-30 (§1, §2, §3, §6: the hold `emulation` of [ADR-0605](ADR-0605-a-client-emulates-the-users-preferences-as-a-hold-of-its-window.md))
- **Revised:** 2026-12-29 (§7, §9: a session starts with every authority and a front end takes away what was not granted, checked by `Driver`, there being no `Device`; an authority granted for no listed tool is refused at the start; what `session.close` does over MCP; what `app.launch` starts, and who ends it)
- **Revised:** 2026-12-28 (§1, §3, §9: the hold `dialog` and the authority `files` of [ADR-0558](ADR-0558-a-windows-dialog-is-a-question-its-development-client-may-answer-in-the-systems-place.md))
- **Revised:** 2026-12-23 (§4, input paths: a key a screen reader sends on is the lane's; §4, withdrawal: a client that went, and a driver whose own budget ended, withdraw too, and what a session, a command and a run do with a `cancel` is stated; §5, §7, §8 and the rows on a run: the runs of an app are no longer counted, ADR-0502; §7, the end: a call a leaving client waits for is withdrawn, so its trace is whole, and a client that does not read holds up neither; §7, the adapter: a server that keeps traces has one connection, with a trace of each; §7, a drive session: `session.close` ends it, its file names no epoch, and it takes no recording or subscription; §8, the connection's sink: it takes an event, one it loses is counted with the events dropped, and a line that cannot be read ends its conversation), 2026-12-24 (§5: `ErrorObject` is one pointer wide itself, so nothing returns it in a `Box`; §7, the adapter: a wait goes over a connection of its own and holds up no call after it; §10: a client that asks is told that a call goes on, and why no call is answered with a task), 2026-12-25 (§3: one trait whose handler is handed `LeaseHold` of its row's kind, and what of a handler the compiler does not hold; §8, a filter: a wait is refused as a subscription is, and `window.announcement_added` is emitted)
- **Supersedes:** the sections §12 names, each for the clause it quotes there:
  [ADR-0095](ADR-0095-agent-protocol-schema-crate.md) §3's sentence on an action that times out;
  [ADR-0176](ADR-0176-presentation-animation-playback.md)'s on a mutating request that does;
  [ADR-0238](ADR-0238-flui-driver-protocol.md) §5 and §9;
  [ADR-0239](ADR-0239-every-debug-app-hosts-the-driver-agent.md) §5's first sentence;
  [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) §4 and §8, and the
  clauses of §9 and §11 on input leases and recordings;
  [ADR-0395](ADR-0395-a-rebuild-is-shown-over-the-app-it-will-replace.md) §2's sentence on the
  latest report and §4;
  [ADR-0401](ADR-0401-flui-run-serves-its-reload-at-an-endpoint-the-session-file-names.md) §2's
  sentence on the reload of a client that goes;
  [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md)
  §1's drain list on leases and recordings;
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) §3's
  core set and `app.launch`'s tier, §5's filter that selects nothing, and §7's last sentence;
  [ADR-0410](ADR-0410-the-agents-device-owns-the-scroll-or-trackpad-gesture-under-way.md) where
  it lets a window give more than one lease that holds input
- **Superseded-by:** [ADR-0486](ADR-0486-a-tool-answers-a-model-in-lines-of-elements-and-an-image-in-window-points-within-a-budget.md)
  for §10 only (what a tool that holds elements answers with, the size of a screenshot's image, and
  the hints `destructiveHint` and `openWorldHint`);
  [ADR-0502](ADR-0502-a-handle-a-front-end-shows-carries-a-mark-of-its-run.md) for §5 only (the count
  of an app's runs, `RunTag`, and what was made of it: a handle's qualifier, a hold's too, an
  outline's first line, `Handles`, `parse_call` and the record of each tag's epoch; and that a
  request of `flui_driver`'s own connections names no epoch), and for the rule of §4 and §7 on what
  is sent again (an act too, where another run of the app refused it unlooked at)
- **Related:** [ADR-0238](ADR-0238-flui-driver-protocol.md) (the protocol and its front ends);
  [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) (the conversation, the
  driver's seat, held input, recordings);
  [ADR-0395](ADR-0395-a-rebuild-is-shown-over-the-app-it-will-replace.md) (the build status and
  the timeout rule);
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) (the names
  used here, and the questions it left to this record);
  [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (a `Tester`'s connection, which takes a window's driver lease);
  [ADR-0401](ADR-0401-flui-run-serves-its-reload-at-an-endpoint-the-session-file-names.md) (the
  run endpoint, whose shape the drive endpoint copies);
  [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md)
  (how the runtime reaches the agent);
  [ADR-0342](ADR-0342-a-value-added-to-a-closed-union-breaks-the-agent-protocol.md) (what a
  protocol version may add);
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (state is committed
  before user code runs);
  [ADR-0410](ADR-0410-the-agents-device-owns-the-scroll-or-trackpad-gesture-under-way.md) (the
  gesture under way)
- **Sources:** the Model Context Protocol revision 2026-07-28, cited by page under
  <https://modelcontextprotocol.io/specification/2026-07-28/>; `rmcp` 3.12.1
  (<https://docs.rs/rmcp/3.12.1/rmcp/>); `flutter/flutter` at tag `3.50.2`;
  `microsoft/playwright-mcp@2337aff021` `README.md` and `dart-lang/ai@04525f2972`
  `pkgs/dart_mcp_server/`, the pins ADR-0403 reads them at, and the same files at `main` on
  2026-12-08 where a line says so. FLUI's own code is cited at `d6e0155f0a`.

## Context and problem statement

ADR-0403 names the protocol's methods and leaves open how a front end serves them when its
connection to the app can end before its caller's next call. `flui mcp` dials again inside a
call, and a `flui drive` command connects, calls once and exits. Six kinds of state outlive the
call that made them, and today they have three owners and five ways to end:

| State a call leaves | Owner today | Ends | Evidence |
|---|---|---|---|
| Held input: contacts, keys, the gesture under way, queued injections, acts held for actionability | the connection's `InputLease`, one per window | the lease's drop is pushed onto a list beside the inbox and counted before the next drain reads its commands | `crates/flui-view/src/dev_agent.rs:553`; `crates/flui-runtime/src/ui_runtime/agent.rs:667`, `:751`; `ui_runtime/commands.rs:578` |
| A perf span | the same lease, taken by an observer too | with the lease | `ui_runtime/agent_perf.rs:40`; `agent/dispatch.rs:253` (a list of fourteen method names) |
| A recording | the conversation, which holds its reading end | the reading end's drop, found by a sweep | `agent/dispatch.rs:771`; `ui_runtime/agent_record.rs:41` |
| A subscription | the conversation, with a stream in each window it reached and a cursor of the app's events | with it; a window at its bound is asked again at every drain | `agent/dispatch.rs:551`, `:683`; `ui_runtime/agent_events.rs:35` |
| The animation clock's rate | the window, with no holder | never: an app whose driver went with the rate at zero stays frozen | `ui_runtime/agent_serve.rs:676`; `presentation/motion.rs:107` |
| The build status | the window, with no holder | at the next report | `crates/flui-runtime/src/build_overlay.rs:63` |

Around them:

| Fact | Evidence |
|---|---|
| The owner's inbox is bounded (256 commands) and refuses a command when full, which is why a lease's release travels beside it | `ui_runtime/mod.rs:78`; `ui_runtime/construct.rs:125`; `ui_runtime/commands.rs:410` |
| A release is taken after the commands of the drain that counted it, so a call a later driver sent before that drain runs before the earlier driver's release | `ui_runtime/commands.rs:578`; `ui_runtime/agent_input.rs:913`, `:926` |
| A conversation frees the driver's seat before its leases are dropped: `Drop for Session` runs, then its fields go | `agent/session.rs:555` |
| A call whose answer timed out stays queued and runs at the owner's next drain; only a wait and a held act whose asker went are let go | `crates/flui-runtime/src/agent/mod.rs:37`; `ui_runtime/agent_wait.rs:137`; `ui_runtime/agent_held.rs:234` |
| No request can be withdrawn, and a wait holds out up to 24 hours while the conversation serves one request at a time | `crates/flui-protocol/src/wait.rs:106` |
| `flui mcp` dials again inside a call and tells its caller nothing: a broken connection is replaced, and a call that does not change the app is sent again | `crates/flui-cli/src/agent/mcp.rs:496`, `:555` |
| The CLI's client queues incoming lines without a bound, and `flui mcp` reads them only while a request waits | `crates/flui-cli/src/agent/client.rs:111`, `:170` |
| A recording's and a subscription's number is counted from 1 on each connection, so a number names another recording on the next | `crates/flui-protocol/src/record.rs:88`; `events.rs:89` |
| A window's handle is its presentation's number and an element's is its node's generational id: both start again in the process that replaces the app | `ui_runtime/agent.rs:424`; `crates/flui-protocol/src/tree.rs:131` |
| `recording.start` (`record.start` in the code), `perf.start` and `events.subscribe` are `read_only` rows that leave state: a start that timed out is answered retry `soon`, and the retry starts a second | `crates/flui-protocol/src/method.rs:77` (`changes_app`), `:676`, `:669`, `:635` |
| A recording's and a subscription's window are kept by the conversation in a map from its number, beside the summary it counts as rows pass | `agent/dispatch.rs:550`, `:766` |
| The shipped server speaks the handshake revisions only, declares tools only, and writes one or two of the four hints | `mcp.rs:54`, `:149`, `:169`, `:215` |
| `app.launch` (`session.launch` in the code) is a core row and takes any executable with arguments | `method.rs:571`; `crates/flui-protocol/src/session.rs:283` |
| Four shipped tools hold state as observers: `flui record` a recording, `flui perf record` a span, `flui run` the build status and a subscription to its reloads | `crates/flui-cli/src/commands/record.rs:62`; `commands/perf/record.rs:65`; `agent/build_report.rs:71`; `agent/reload_outcome.rs:173` |
| MCP 2026-07-28 has no session: the tool set "MUST NOT vary per-connection", a server "cannot rely on implicit per-connection state" and names a tool's state by an explicit handle, a cancelled request should stop and get no response, and an omitted hint reads as destructive and open-world | `server/tools`, "Capabilities" and "Stateful Tools"; `basic/utilities/cancellation`; `schema`, `ToolAnnotations` |

Scope: `flui-protocol`'s method table and envelope, `flui-view`'s agent seam, `flui-runtime`'s
agent service and the agent side of `UiRuntime`, `flui-driver`'s connection and `mcp` adapter,
and `flui-cli`'s `flui drive` and `flui mcp`. No method's name changes.

Who owns what a development client leaves in the app, what orders its release, what does a
row of the method table say about it, and what may a front end whose caller outlives its
connection say, list and cause?

## Decision drivers

- One owner for each piece of state, and a release ordered by the structure that carries it,
  not by a rule beside it (AGENTS.md, "Recurring defects": state spread over several records
  whose rules disagree for some order of events).
- A rule is a type, a column of the table or a table test; a list of method names is none of
  those (ADR-0303; AGENTS.md, "a check that covers only the forms its author wrote").
- Accepted work is delivered or refused with a typed error on every exit: a call, a hold and a
  release, when the client goes, the window closes, a handler panics or the inbox is full.
- A copy of state misses its source: a front end holds no mirror of what the app holds.
- A person's desktop, files and other processes are not a model's to reach without that
  person's flag, and a hint is never left to its default.
- Context is a model's budget: the default list stays at thirteen tools, a reference stays
  short, and a stream never lands in the context.
- The four tools that observe beside a driver keep working.

The targets, each held by a test of "Confirmation":

| Target | Bar | Held by |
|---|---|---|
| What a lease's end leaves in its window | nothing, after one owner turn | `a_lease_end_releases_every_hold_in_one_owner_turn` |
| Inbox places a lease takes; places its end can find taken; leases a runtime admits | 0; 0; 256, the 257th refused `busy` | `a_runtime_admits_as_many_leases_as_it_keeps_end_places_for`; `a_lease_end_is_admitted_into_a_full_inbox`; `a_steady_stream_of_commands_allocates_nothing_in_the_inbox` |
| What a command's place costs its sender | one atomic compare-and-swap, no allocation | `sending_a_command_allocates_nothing_for_its_place` (`CountingAllocator`) |
| Lines a front end holds between its socket and its sink | 1, the line in the sink's hands: a sink that blocks stops the reading, and the app closes the conversation at its bound of 1024 | `a_blocked_sink_stops_the_reading_until_the_app_closes_at_its_bound` |
| Dead entries a conversation keeps for windows that closed | 0 after its next open or `session.holds` once the closed window's stream is read out; until then its lease is kept for those lines and asked nothing | `a_conversation_drops_the_lease_of_a_closed_window` |
| A recording's or a subscription's number | below 2^32, so exact in a JSON reader that holds a double | `a_hold_number_is_minted_below_two_to_the_thirty_two` |
| Characters a mark adds to every handle a front end prints, an outline's included | 5, an `@` and four of the run's epoch (ADR-0502) | `a_handle_names_its_run_in_five_characters_and_reads_back` |
| Tools listed with no flag | 13 | `the_core_set_is_the_thirteen_tools_mcp_lists_by_default` |

## Considered options

Who owns what a call leaves:

1. The connection owns what it started; the window keeps the clock and the build status.
2. A window lease that records what it holds and restores the clock, with a ledger in the
   adapter.
3. The window's runtime owns every hold under the caller's lease, and the lease's open and end
   are commands of the owner's inbox (chosen).
4. The front end's process owns the state and undoes it when it exits, as Playwright MCP's
   server owns its browser context.
5. A hold outlives its connection under a named handle with a time to live.
6. No hold: each call is a whole flow, as Maestro's `run`.

What a row says:

7. The effect alone.
8. A hold column of takes and releases, a reach column, and two predicates on the row.
9. A `leaves` column the compiler ties to a function of the parameters and to the handler's
   reach, a table test that ties the handler to that function, and the authority a row needs
   (chosen).
10. A row for each behaviour: `clock.set_rate`, `clock.step`, `clock.state`.
11. Hints written by hand for each tool, as the Dart and Flutter MCP server writes them.

A command that connects, calls and exits:

12. It sends every row; what it leaves ends as it exits.
13. It refuses a sequence that leaves input held and keeps its connection for a `--for` time.
14. It refuses a call that would change a hold, and a `flui drive session` process keeps one
    connection that later commands call through (chosen).

Events and recordings to a model:

15. MCP's `subscriptions/listen` over resources the adapter declares.
16. Journals read with `since`, and a recording as a file the result links (chosen).
17. The Tasks extension, one task for each stream.

What a model may cause:

18. Tiers alone.
19. Host-reaching rows in tiers of their own.
20. A grant the person gives at start, checked where the host is reached (chosen).
21. A confirmation asked of the person at each call (`input_required`).

Revisions:

22. 2026-07-28 alone.
23. The handshake revisions alone, as shipped.
24. Both, chosen by how the client opens (chosen).

## Decision

Chosen: 3, 9, 14, 16, 20 and 24. A lease is the one record of what a client left in a window,
it lives in the window's runtime, and it ends by a command that queues behind its own calls.
Everything a front end needs follows from the app's answers and from columns of the table.

### §1. A lease, and the holds it owns

A **hold** is state a call leaves in a window after its answer. The kinds are a closed list:

```rust
// flui_protocol::method
vocabulary! {
    pub enum Hold {
        /// Contacts down, keys pressed, the gesture under way (ADR-0410), and with them the
        /// injections queued and the acts held for actionability.
        Input => "input",
        /// A rate of the animation clock other than the presentation's own.
        Clock => "clock",
        /// A perf span.
        Span => "span",
        /// A recording's tap.
        Recording => "recording",
        /// An event subscription.
        Subscription => "subscription",
        /// What the development tools draw over the window: the build status.
        Overlay => "overlay",
        /// Who answers the window's dialogs (ADR-0558).
        Dialog => "dialog",
        /// The preferences a client set for the window in its host's place (ADR-0605).
        Emulation => "emulation",
    }
}
```

A **lease** is one client's standing in one window. The window's runtime keeps the table of
its leases on the owner thread, and the table is the one record of who holds what:

```rust
// flui_view::dev_agent
/// One client's standing in one window. `Send`, not `Clone`: one holder, one end.
pub struct WindowLease { /* the window, the lease's id, its end place, its stream */ }

impl AgentWindow {
    /// Ask the window for a lease. The owner admits it by delivering it (§2).
    pub fn lease(&self, role: ClientRole) -> Result<AgentAnswer<WindowLease>, ErrorObject>;
}
impl WindowLease {
    /// Any row the window serves through a lease, the four rows of recordings and
    /// subscriptions included.
    pub fn call<M: LeaseMethod>(&self, params: M::Params)
        -> Result<AgentAnswer<M::Output>, ErrorObject>;
    /// The lease's one stream: its subscriptions' events and its recordings' rows, bounded,
    /// with a gap counted for what it had no room for.
    pub fn stream(&self) -> &LeaseStream;
    /// The window's close ended the lease (§2).
    pub fn is_ended(&self) -> bool;
    /// End the lease now (§2). Never unwinds.
    pub fn end(self);
}

// flui_runtime::ui_runtime::agent_lease, owner thread only
pub(crate) struct Leases {
    driver: Option<Lease<DriverHolds>>,
    observers: Vec<Lease<ObserverHolds>>,
    /// The lease whose report set the build status the window draws; the status itself is
    /// `PresentationState::build_banner`'s.
    overlay: Option<LeaseId>,
    /* the leases' ids and the numbers of recordings and subscriptions */
}
/// What a lease that only observes can hold.
struct ObserverHolds {
    span: Option<PerfSpan>,
    /// Each with the summary its tap counts as it writes a row.
    recordings: Vec<RecordingHold>,
    subscriptions: Vec<Subscriber>,
}
/// What the window's one driver lease can hold beside what an observer can.
struct DriverHolds {
    observed: ObserverHolds,
    clock: Option<PlaybackRate>,
    /// Whether it answers the window's dialogs in the system's place (ADR-0558 §2).
    dialogs: bool,
    /// Whether it set the preferences the window emulates (ADR-0605); the window keeps which.
    emulation: bool,
}
```

Held input, its queued injections and the acts held for actionability stay in the window's
`AgentInput` and `HeldActs`, keyed by the driver lease that made them: a window has one driver
lease, so they have one holder, and the release names them beside the fields of `DriverHolds`.

- **One door.** `AgentWindow::lease` is the only way to ask a window anything.
  `AgentWindow::call`, `subscribe`, `record` and `input_lease`, `InputLease`, `AgentEvents` and
  `AgentRecording` as a reading end for each hold, the port's list of released leases and its
  count before the drain, the dispatcher's `LEASED` list of method names, its `Recordings` and
  `Subscriptions` with their number-to-window maps and `Recorded::count`, `Subscribed::asked`
  and `reached`, and the sweep that finds a recording whose reader went are deleted in the
  change that builds this section. `recording.start`, `recording.stop`, `events.subscribe` and
  `events.unsubscribe` name their window in their parameters, a stop as its start did, and the
  conversation passes one that names a window to that window's lease: it keeps no record of a
  recording or a subscription, and a row reaches the lease's stream whether or not its start's
  answer reached the client. A conversation holds one lease for each window it has called,
  opened with its hello's role on first use. Before it opens another and before it asks what its
  leases hold for `session.holds`, it drops each lease that is spent: ended and its stream read out,
  so the lines a closed window sent are not lost. A lease that ended with lines still unread stays
  until the conversation has passed them on, and `session.holds` asks only the leases not ended, so
  a window that closed leaves no entry past the next open or `session.holds` after its stream is
  read out. An in-process connection (ADR-0400) holds its leases the same way.
- **An observer cannot hold input, a clock rate, the dialogs or an emulation.** The type has no field
  for any of them. The method table states the same from the other side: a row whose hold is `Input`,
  `Clock`, `Dialog` or `Emulation` has an effect that changes the app, by a `const` assertion in the
  table's macro, and
  `ClientRole::may_call` already refuses an observer such a row (ADR-0395 §1).
- **The window reads a hold; nothing is restored.** The clock runs at the driver lease's rate
  while that lease holds one and at the presentation's own rate otherwise. The build status
  is the window's one value, drawn from `PresentationState::build_banner`, and `Leases::overlay`
  names the lease whose report set it: a report sets it whichever lease set it before, so the
  window draws the latest, and a lease's end clears it only when that lease set it, so no older
  report comes back. A lease that ends takes its values out of the table, and the next read finds
  what is left.
- **Bounds.** A window admits one driver lease and at most 7 observers' leases, and a runtime
  at most 32 observers' leases; one more observer is refused `busy`, retry `soon`, and a window's
  driver finds its place past them. A runtime keeps an end place for at most 256 leases of any
  role (`MAX_RUNTIME_LEASES`), the drivers' among them, and the 257th open is refused `busy`,
  retry `soon`: the inbox is a channel of its 256 command places and those 256 end places. A
  lease holds one span, 4 recordings and 16 subscriptions, and
  its stream 1024 lines; a window keeps 64 subscriptions and 8 spans, and a runtime 8
  recordings, of which observers' leases hold at most 6, so a driver's `recording.start` finds
  a place. The runtime counts them from the lease tables when it admits one, since the lease
  states its role: no counter is kept beside them. `Limits::recordings` leaves the service.
- **A window's subscription is one hold of one lease.** Its filters name the lease's window,
  and a filter that names no window is resolved once, as the subscription is made, to the app's
  only window, as a locator that names none is (`agent/dispatch.rs:415`, `only_window`); a
  filter that names another window is `invalid_argument`. A window at its bound refuses the
  subscription to its caller, `busy`, retry `soon`: nothing asks again in the background. A
  client that follows a window opened later reads `window.list` and subscribes there.
- **A subscription to the app's events is not a hold.** An event that is no window's
  (`app.reloaded`) is read from the service's bounded log through a cursor
  (`agent/process_events.rs`). The cursor is the conversation's position in a log the service
  keeps whoever reads it: it leaves nothing in a window or on the owner thread, so it has no
  lease to live in. It is the conversation's one other piece of client state, the field
  `Session::app_subscriptions`, bounded by `Limits::subscriptions` (16), which stays, and it
  goes with the conversation; `session.holds` lists it apart (§6). A subscription selects the
  app's events or one window's, never both: a mix is `invalid_argument`.
- **What else ends a hold.** The row that releases it (`input.release_actions`, `perf.stop`,
  `recording.stop`, `events.unsubscribe`, `clock.set` to the presentation's own rate); the
  window's close, which ends every lease in it (§2); and the runtime's drop. A recording that
  ended by itself is kept by its lease, with what it came to, until `recording.stop` names it
  or the lease ends.

### §2. A lease opens and ends by a command of the owner's inbox

```rust
// flui_runtime::ui_runtime::commands
/// One of the inbox's 256 places, taken before its command exists. Not `Clone`. The owner
/// frees the place when it takes the command, and a permit dropped unsent frees its own.
pub(crate) struct InboxPermit { /* the inbox's count of free places */ }

/// The most leases one runtime keeps an end place for, over all its windows.
pub(crate) const MAX_RUNTIME_LEASES: usize = 256;

/// The place a lease keeps for its end, outside the inbox's 256, counted in `kept` among the
/// runtime's `MAX_RUNTIME_LEASES` until the owner takes the end or spends the place unsent.
/// The first of the lease's end (`take`) and the owner's `spend` (a close, a lease refused or
/// undelivered, the place's drop) gets it; every later one gets nothing.
pub(crate) struct EndPlace { spent: AtomicBool, kept: Arc<AtomicUsize> }
/// The right to send one `AgentLeaseEnd`. Not `Clone`.
pub(crate) struct EndPermit(/* private */);
impl EndPlace {
    pub(crate) fn take(&self) -> Option<EndPermit>;
    /// Spends the place unsent and gives it back to `kept`; a place taken already is given
    /// back when the owner takes its end.
    pub(crate) fn spend(&self);
}

impl UiCommandSender {
    /// `None` when every one of the 256 places is taken.
    pub(super) fn reserve(&self) -> Option<InboxPermit<'_>>;
    /// An end place among the runtime's `MAX_RUNTIME_LEASES`; `None` when every one is kept.
    pub(super) fn keep_end_place(&self) -> Option<EndPlace>;
    /// Cannot be refused for room. `OwnerGone` when the runtime has dropped.
    pub(super) fn send_reserved(&self, place: InboxPermit, command: UiCommand)
        -> Result<(), CommandSendError>;
    pub(super) fn send_end(&self, place: EndPermit, command: UiCommand)
        -> Result<(), CommandSendError>;
}

pub enum UiCommand {
    // …
    /// Admit a lease on the addressed presentation and deliver it.
    AgentLeaseOpen { presentation_id: PresentationId, role: ClientRole,
                     reply: Reply<WindowLease> },
    /// End a lease: release everything it holds, in this owner turn.
    AgentLeaseEnd { presentation_id: PresentationId, lease: LeaseId },
}

// flui_view::__runtime
impl<T> Reply<T> {
    /// Send the answer, or give it back when nobody takes it.
    pub fn deliver(&self, answer: Result<T, ErrorObject>) -> Result<(), Result<T, ErrorObject>>;
}
/// The owner's, for a lease it could not deliver: spends its end place and sends no end.
pub fn withdraw_lease(lease: WindowLease);
```

Every command enters the inbox with a place: `send` is `reserve` then `send_reserved`, one
compare-and-swap on the count and no allocation. The channel holds 256 commands and
`MAX_RUNTIME_LEASES` ends, and a lease is admitted only with an end place kept, so a command
sent with a permit or an end place always has room.

- **Open.** `AgentWindow::lease` reserves the open's place and is refused `busy`, retry `soon`,
  when it cannot. The owner mints the lease's id from an `IdMint` of the window, never reused,
  puts the lease in the table with a new `EndPlace` and sends the `WindowLease` with
  `Reply::deliver`, which carries the place as a value of the port's that `flui-view` does not
  open (`AgentPort` is the seam, and the place's type stays in `flui-runtime`). The owner admits
  a lease only by delivering it: when the asker has gone, `deliver` gives the lease back, and
  the owner withdraws it in the same turn, taking it out of the table, with no end queued. A
  lease delivered into an answer its asker drops unread ends from the asker's thread as any
  drop does, before that asker's conversation frees its seat. The window has one driver's seat:
  an open as `driver` while a driver lease is in the table is refused `not_driver`, retry
  `soon`. Whether the seat is free is read by the owner from the table, in the order the inbox
  gives, so a wire driver and a test's in-process connection cannot both hold it.
- **End.** `WindowLease::end` takes the end place; when it gets it, it sends `AgentLeaseEnd`
  with that place, which cannot be refused for room, and then wakes the owner under `catch`. A
  wake that unwinds is traced and its payload goes to `discard_payload`, as ADR-0288 §3 has the
  agent's transport never fail the code that woke it; its ticket stays in the inbox's wake debt,
  so the next ingress delivers it. When the close already took the place, `end` sends nothing.
  `end` never unwinds, so `Drop for WindowLease` calls it and a lease dropped while another
  unwinds (a conversation's fields, a `Tester` with leases in several windows, an answer
  dropped unread) cannot abort the process. The end follows every call the lease sent: a call
  borrows the lease and has enqueued its command when it returns, and `end` needs the lease no
  longer borrowed, so the compiler and the queue's order place the end last. It precedes every
  command sent after it, the next driver's open among them.
- **One owner turn.** The owner takes the lease out of the table first, then releases what it
  held in the order `release_lease` (`ui_runtime/agent_lease.rs`) runs, which destructures
  `DriverHolds` and `ObserverHolds` with no `..`, so a kind added later does not build until its
  release is written. The window's own state is committed before any app code runs (ADR-0287):
  the clock's rate is put back at the presentation's own (`restore_own_motion_rate`), the emulated
  preferences give way to the host's latest report (ADR-0605 §1) and the
  build status cleared when this lease set it (`BuildBanner::clear`), a window field the
  compiler does not tie to the lease, held by
  `a_lease_end_releases_every_hold_in_one_owner_turn`. Then, each item under one `FirstPanic`:
  contacts cancelled and keys lifted, the latest first, and the gesture under way taken back,
  the queued injections and held acts answered `gone`; its parked requests answered `gone` (a
  wait, a layer read parked for the next scene or staged in a pending frame), and a reading an
  act of it owes answered without the reading, since the act ran; a dialog it was to answer handed to
  the system; the root's host told of the preferences; the span; each recording's
  tap, with no `end` row, since its reader went with the holder; each subscription; and the
  lease's stream. Each item is released contact by contact, key by key, tap by tap, so a
  handler of the app that panics on one cancelled contact keeps neither the next contact nor
  any other kind held, and the first panic continues after the last release. The askers of the
  parked requests went with the holder, so each send finds nobody and costs nothing.
- **A window that closes.** The close ends every lease in it before it answers any parked job.
  Each lease is taken out and its end place spent, so `is_ended` reads true and a later `end`
  sends nothing; each recording ends with its `end` row, each stream that selects it gets
  `window.closed`, and the stream ends. No code of the application runs in this step, so a
  recording's end calls no tap of the application. Then each job an agent parked on the window
  is answered `gone`, so a reader finds a stream's last lines ahead of those answers. The
  runtime's drop does the same as it withdraws each window. An end the holder sent before the
  close took the place names a presentation that is gone when the owner takes it, and is
  dropped. A runtime that dropped answers an end `OwnerGone`: in every case, nothing is held.
- **The seam.** Every transition of the table is a method of
  `ui_runtime::agent_side::AgentSide` (ADR-0402 §1) that returns its `FirstPanic`:
  `open_lease`, `serve_lease_call`, `end_lease` and `end_leases_of`. A close, and the runtime's
  drop as it withdraws each window, end every lease of the window through
  `AgentSide::end_leases_of` before the jobs parked on it are answered `gone`; the drain, the
  close and the drop reach the table through these methods alone. The frame reads the clock's rate from the presentation's `MotionClock`
  and the build status from its `BuildBanner`, and the rows that set them write them
  (`clock.set`, `build.report`) while a lease's release puts them back
  (`restore_own_motion_rate`, `BuildBanner::clear`), so a row's write reaches the frame in the
  turn it is made. A write or a release that changes the rate or the status drawn marks frame
  demand and wakes a frame, as `clock.set` does, so an app a lease left at rate 0 runs
  again without anyone pumping it. A binary without an agent keeps the clock and the banner and
  links no lease.
- **The seat of ADR-0288 §8 stands, restated whole.** The hello names what its client may do:
  `Hello.role`, a `ClientRole` of `driver` (the default) or `observer`. One conversation holds
  the service's driver seat at a time; a second driver's hello is refused `not_driver`, retry
  `soon`, and closed. An observer reads, subscribes and annotates beside the driver: its hello
  lists only the methods it may call, a call of its that changes the app is answered
  `not_driver`, and it never claims the exit on disconnect. When the driver's conversation
  ends, by its client or by `close` and `refuse_and_close`, it lets go of its requests, ends
  each of its leases with `end`, then frees the seat, so the next driver's first open queues
  behind the last one's ends; with the obligation of ADR-0288 §5 the obligation runs and a
  later driver's hello is answered `shutting_down`. The service's seat admits a conversation;
  the window's seat owns what a driver holds. They cannot disagree to a driver's harm: a window
  whose seat is still taken answers `not_driver`, retry `soon`.

### §3. A row says what it leaves and what it needs

```rust
// flui_protocol::method
pub enum Leaves {
    /// Nothing outlives the answer.
    Nothing,
    /// Plays through the lease's hold of this kind and leaves the app's copy of it as it found
    /// it on every exit of its handler. On the `os` path the presses are the lane's (§4).
    Plays(Hold),
    /// Sets the lease's one hold of this kind, or lets it go.
    Touches(Hold),
    /// Can make a hold of this kind beside what the lease holds.
    Makes(Hold),
}

/// What one call does to the hold its row names.
pub enum Change {
    /// Leaves the hold as it found it: a gesture, a clock's step or read.
    Passes,
    /// Writes the lease's one hold of the kind to the value the parameters name, the empty one
    /// included. A repeat leaves the same.
    Sets,
    /// Makes a hold, or changes held input. A repeat makes a second or is refused.
    Makes,
    /// Lets go the hold the parameters name and answers what it came to. A repeat finds none.
    Releases,
}

vocabulary! {
    /// What the person must have granted a front end before it sends a row (§9).
    pub enum Authority {
        /// The operating system's input queue and its view of the app: a lane.
        Os => "os",
        /// Starting a process, or a device.
        Launch => "launch",
        /// Dialing an endpoint the caller names.
        Attach => "attach",
        /// Giving the application a path of its machine (ADR-0558).
        Files => "files",
        /// Taking and refusing what the tests of the project would change in its files (ADR-0610).
        References => "references",
    }
}

pub trait Method: sealed::Sealed + 'static {
    // NAME, SERVED_BY, EFFECT, TIER as they are
    type Params;
    type Output;
    const LEAVES: Leaves;
    const NEEDS: Option<Authority>;
    /// `held` is the caller's lease as `session.holds` reads it, `None` for one that holds
    /// nothing. It decides only `input.inject`'s and `input.perform_actions`' change; a client
    /// outside a drive session passes `None`, which is exact for the lease it opens for one call.
    fn change(params: &Self::Params, held: Option<&WindowHolds>) -> Change;
    /// Whether this call may be sent again when its answer did not arrive (§4). The two rows
    /// whose change reads `held` change the app, so `repeats` never needs it.
    fn repeats(params: &Self::Params) -> bool {
        !Self::EFFECT.changes_app()
            && matches!(Self::change(params, None), Change::Passes | Change::Sets)
    }
}
```

A row of the table gains two words after its effect, `leaves nothing`, `plays <Hold>`,
`touches <Hold>` or `makes <Hold>`, and `needs <Authority>` where it needs one. The macro
writes `change` for a row that leaves nothing or plays (`Passes`); a row that touches
implements `Touching::touch`, whose return type `Touch` has `Passes`, `Sets` and `Releases`
and no `Makes`; a row that makes implements `Making::made`. A row not declared to make a
hold cannot say that a call made one. Where the code spells a row otherwise, its spelling is
in parentheses.

| Row | Leaves | `change` |
|---|---|---|
| `input.inject`, `input.perform_actions` (`input.perform`) | makes `input` | `Passes` when the sequence, read tick by tick as it plays, leaves the pointers, keys and gesture `held` lists as it found them, else `Makes`: any pointer's cancel takes the gesture back, and a gesture step of a second source while another's is under way makes |
| `input.release_actions` (`input.release`) | touches `input` | `Sets`, to none: a repeat finds nothing held and says so |
| the gestures that play input: `element.tap`, `double_tap`, `long_press`, `drag_to`, `fling`, `swipe`, `pinch`, `press_keys`, `type_text`, `scroll_until_visible` | plays `input` | `Passes`: a gesture that stops part of the way lets go at once of what it pressed, and what the lease held before it stays held (`ui_runtime/agent_input.rs:28`) |
| `clock.set` (`motion.set`) | touches `clock` | `Sets` with a rate, the presentation's own rate setting none; `Passes` with a step or neither |
| `overlay.show_build_status` (`build.report`) | touches `overlay` | `Sets`: a report writes the window's one status for the caller, `succeeded` writing none, so a repeat leaves the same |
| `dialog.set_answerer` | touches `dialog` | `Sets`: who answers is one value of the lease |
| `emulation.set_preferences` | touches `emulation` | `Sets`: the whole set in the place of the one before it, the empty set ending it |
| `audit.text_scale` | plays `emulation` | `Passes`: the set it found is set again on every return |
| `dialog.answer_path` | nothing, needs `files` | the answer ends the dialog |
| `perf.start`, `recording.start` (`record.start`), `events.subscribe` | makes `span`, `recording`, `subscription` | `Makes` |
| `perf.stop`, `recording.stop` (`record.stop`), `events.unsubscribe` | touches the same | `Releases` |
| every other row | nothing | `Passes` |
| `app.launch` (`session.launch`) | nothing, needs `launch` | |
| `session.attach` | nothing, needs `attach` | |
| each row a lane serves | needs `os`, by a `const` assertion | |

`clock.set` stays one row (ADR-0403 §1): the column is the row's bound and `change` is the
call's fact, so a read of the clock is not treated as a hold.

The runtime's dispatch of an `Agent` row is generated from the same words, as ADR-0395 §1 did
for an annotating row. The handler of a row that names `K` is handed `LeaseHold<'_, K>`: the caller's
hold of kind `K` and no other, and for `overlay` the window's one status, which a write takes for
the caller (§1). A row that leaves nothing is handed `LeaseHold<'_, Nothing>`, which has no operation.
Only the module that runs the rows makes a `LeaseHold`. The kind is an associated type of the handler's trait, and the dispatch compiles only where it is
the kind the row's words name, so there is one trait and not one for each word. An operation of
`LeaseHold` writes the lease table and lets it go before it returns (§2), and a queue of input takes
its lease only as the value `LeaseHold<'_, Input>` gives, so an act held for its target carries that
value or sends no input. So a handler that would write another kind of hold than its row names does
not build, nor one of a row that leaves nothing that would write the table or queue input. The
compiler holds the declaration, `change`'s type and the handler's reach into the lease table and the
input queue. An act that waits for its target is kept beside the table, whatever its row names, and is
answered when its lease ends. A handler reads the presentation as before, and what else of it a
handler writes is a reader's to see. That a handler leaves
what its `change` says is a table test (Confirmation), run from an empty lease and from one
that holds every kind: a `Driver` row such as `input.perform_actions` composes the agent's rows
in `flui-driver` and has no handler the runtime generates.

### §4. One rule for a request the client stops waiting for

`Method::repeats` is the rule, and five places read it: the server's timeout answer,
`flui-driver`'s connection, `flui-testing`'s in-process connection (`Headless::call` in
`scenario/headless.rs`), a front end's redial over a broken connection, and the trace's test
generator (`Run::statement` in `trace/codegen.rs`), which leaves out a call that repeats unless it
says whether something held, which the test asserts, and writes every other the trace shows
succeeded (ADR-0241 §7). A recorded call whose parameters its row no longer reads is left out when
the row leaves nothing, checks nothing and does not change the app; any other is written as a
gesture when it is one, and marked `// not generated:` when it is not, never sent to fail on its
parameters.

- **Withdrawal.** A request the conversation stops waiting for, because its budget
  (`reply_timeout` until it goes to its window, and with what the window may hold it for from
  there) ran out, a `cancel` named it or its client
  went, is withdrawn by one atomic step on the request's `Claim`, which the owner's taking of the
  command races. When the owner had not taken it, it never runs, whatever its row, and the
  answer is `timeout` with no `effect` and retry `soon`: nothing reached the app. When the
  owner had taken it, a wait and a held act are let go, as today, and any other call runs to
  its end; the answer is `timeout`, retry `soon` when the call repeats, and `may_have_run` with
  retry `never` when it does not. `session.holds` (§6), on the same connection, says what such
  a call made, set or released. No row is skipped once taken: a release runs whole, and the
  report of a stop goes with the answer nobody waits for.
- **Its bound.** A withdrawn request counts against `Limits::queue` until the owner has taken
  or dropped its command, so withdrawals in a loop cannot stack commands in the inbox past the
  conversation's bound.
- **Cancel.** A client line `{"cancel": <id>}` (`flui_protocol::envelope::Cancel { cancel:
  RequestId }`) is read ahead of the queue and withdraws the request it names, answered as
  above, so a client gets one answer for each id; an id already answered or not held is
  ignored. `flui_driver::Interrupt` is what a caller on another thread raises to have a `Driver`
  send it (`Driver::interruptible`); the call waits up to one second more for the answer, and
  every later one is refused unsent. A `Driver` whose own budget for a call ends sends it too,
  without waiting: an app that was stopped reads both lines when it goes on, and does not run what
  nobody waits for.
- **Its senders.** `flui mcp` withdraws the call of a `notifications/cancelled` and sends that
  request no MCP response, as the revision asks. A drive session sends a client's `cancel` under
  the id it forwarded that client's request with, ignores one naming another client's id, and
  withdraws the call under way of a client that went. `flui drive` withdraws on Ctrl-C, says what
  came of the call and exits 130; an answer that crossed the Ctrl-C is printed, with the same exit
  code, for as long as half a second where its reader does not read. A reload asked of `flui run` is a build and not a command in an inbox: one its loop had not
  taken is not made, and one it had is answered `may_have_run` within half a second while it goes
  on.
- **Redial.** A call whose connection broke before its answer is sent again on a new
  connection only when it repeats. The lease it was asked through has ended, so what it made
  is gone; the caller is told the connection was replaced (§7) and asks again itself.
- Against today's rule (`!changes_app()`) six rows change: `perf.start`, `recording.start` and
  `events.subscribe` stop being retried, and so do `perf.stop`, `recording.stop` and
  `events.unsubscribe`. A build status, which sets, is still sent again.

This restates the rule of three records whole.

*ADR-0288 §4, order and bounds.* Requests run in order, one at a time, so an act followed by a
read reads the act's effect. A conversation holds at most `Limits::queue` requests, waiting,
running, withdrawn and not yet taken or dropped by the owner, and answered but not yet
transmitted; one more is answered `busy`. A `cancel` line is read ahead of the queue. A request
the client stops waiting for is answered by the rule above. Events are taken between answers,
in turn from each lease's stream, while fewer than 64 lines wait to be transmitted; a stream
not read keeps its lines and counts the ones it has no room for. More than 1024 lines waiting
means the client is not reading, and the conversation closes. A window that has no room for a
subscription refuses it to its caller.

*ADR-0395 §4, a call that timed out.* The paragraphs above replace it: the predicate is
`repeats`, where it was `changes_app`.

*ADR-0238 §5, input paths.* Every action names `semantic`, `synthetic` or `os`. A session has a
preferred path, `synthetic` by default on every target. Each result names the path used and
its `effect`, and `require` refuses a fallback. OS input is opt-in and never takes a
developer's desktop unasked: it is announced before the first event (devices and estimated
duration); any input the lane did not inject aborts the run, releases everything and ends it
`cannot_verify` (`interrupted_by_user`), and while a screen reader says that it runs, an injected
key counts as the lane's when the lane has sent that same key, which NVDA takes and sends on as its
own, or is the one NVDA presses to keep a lone modifier from acting; a lane that cannot tell the
user's input from its own
refuses OS input on a shared desktop; the session and report name an isolation mode (Windows
Sandbox or a second session, Xvfb or a separate seat, an emulator, the Simulator, headless
Chrome) or `shared`. For `os` input, `ran` means the app's input journal observed the event;
otherwise the effect is `may_have_run`. No call is sent again unless it repeats, or another run of the
app than the one it was meant for refused it unlooked at (ADR-0502 §3). Input is a
typed per-device action sequence in BiDi `input.performActions` form (pointer: mouse, touch or
pen; wheel; keys; text; IME; trackpad). A gesture is the agent's row on the synthetic and
semantic paths, held by the window until its target is actionable (ADR-0400 §2); on the `os`
path the driver composes it from the agent's methods and its lane. A front end reaches the
`os` path only through a lane, and has one only with the `os` authority (§9). What a lane
pressed is held by the operating system for the front end's process, outside every lease: the
lane lets it go when the gesture ends or fails, when the front end's app connection is
replaced (§7) and when the lane is dropped, and not when that process is killed.

### §5. A reference names the run that minted it

```rust
// flui_protocol::session
/// One run of an app's agent service, or of a `flui run`'s run endpoint, drawn at random and
/// compared for equality only. Printed as seven characters of lower-case Crockford base 32
/// (`3k7f2m9`).
pub struct Epoch(NonZeroU32);
impl Epoch {
    /// The epoch the host's `draw` gives; a zero is drawn again. A host makes its epochs here:
    /// a constant would tell no run from another.
    pub fn try_new<E>(
        draw: impl FnMut() -> Result<u32, E>,
    ) -> Result<Self, EpochUnavailable<E>>;
}

pub struct HelloReply { /* … */ pub epoch: Epoch }

// flui_protocol::envelope
pub struct Request<P> { /* … */ pub epoch: Option<Epoch> }
impl<P> Request<P> {
    /// Whether run `run` may answer the request: `stale` for one that names another run. The
    /// one form of the check, for the app's service and `flui run`'s endpoint alike.
    pub fn check_run(&self, run: Epoch) -> Result<(), ErrorObject>;
}

// flui_runtime::agent
pub struct ServiceConfig { /* … */ pub epoch: Epoch }
```

- **The source is the host's.** A native host passes the operating system's (`getrandom`), as
  `flui run` does for its endpoint; the browser host the page's `crypto.getRandomValues`,
  through `getrandom`'s `wasm_js` backend, which `flui-app`'s wasm32 target turns on; a headless
  host the count of the services its process has made, so a headless run stays deterministic and
  no two of its services are one run. A draw of zero is drawn again. A source that fails, or
  draws zero four times, is `EpochUnavailable`: the host starts no agent service and traces the
  error, since a service whose run cannot be told from another would let a handle name the
  wrong node.
- **The app checks.** Every hello reply names the epoch. A request line may carry
  `epoch` beside `id`, `method` and `params`. A request whose epoch is not the service's is
  answered `stale`, retry `never`, with a handle of kind `process`, before its method is looked
  up and its parameters are read: no handle and no journal cursor in it is looked up.
- **What a front end shows of a run, and reads back**, is
  [ADR-0502](ADR-0502-a-handle-a-front-end-shows-carries-a-mark-of-its-run.md)'s: every window and
  element carries a mark cut from the epoch, a call goes to the run its handles are of or nowhere,
  and every request of a `flui_driver` connection names the epoch of the hello it read.
- **The run endpoint** (ADR-0401 §2) names an epoch of its own, drawn by `flui run` once for its
  process from the operating system's source. None of its rows takes or answers a handle, so
  nothing is marked there.
- A handle of the same run stays the app's (ADR-0238 §4): an element or a window named by one
  connection is valid on the next and for another client, which is what lets one command use
  the handle another printed. A lease is not part of a window's or an element's handle.
- A window mints the numbers of its recordings and subscriptions, one mint for both and the
  window's life, and a row that ends one names the window beside the number (§1), so the pair
  names one hold in that run. The service mints the numbers of the subscriptions to the app's
  own events (`AtomicIdMint`, since conversations run on several threads), which name no window.
  Both stay below 2^32 (`RecordingNumber`, `SubscriptionNumber`); past it the start is refused
  `busy`, retry `never`. A hold is found only through the lease that holds it: from any other it
  is `unknown_handle`.
- `flui_driver::Driver` does not dial again: a connection is one conversation with one run,
  so the handles a Rust test holds cannot outlive their run, and carry no mark.
- A match of two epochs by chance has probability 2^-32 for each replaced run, and then only a
  handle whose number also names something live is taken.

### §6. `session.holds`

```rust
/// What the caller's leases hold, window by window.
SessionHolds = "session.holds", Agent, ReadOnly, leaves nothing, Control,
    $crate::session::Empty => $crate::session::Holds;

pub struct Holds {
    pub windows: Vec<WindowHolds>,
    /// The conversation's subscriptions to the app's events, no window's (§1).
    pub app_subscriptions: Vec<SubscriptionNumber>,
}
pub struct WindowHolds {
    pub window: WindowId,
    /// The sequence's names of the pointer sources with a contact down, and the keys pressed.
    pub pointers: Vec<String>, pub keys: Vec<String>, pub gesture: bool,
    /// Input of the lease still queued, playing or held for its target in the window.
    pub input_queued: bool,
    pub clock_rate: Option<f64>,
    pub span: bool,
    pub recordings: Vec<RecordingNumber>, pub subscriptions: Vec<SubscriptionNumber>,
    /// The preferences the lease emulates in the window, absent where it emulates none.
    pub emulated: Option<EmulatedPreferences>,
    /// The build status the window draws was set by this lease.
    pub build_status: bool,
}
```

The conversation drops each lease that is spent (ended and its stream read out, §1), then asks
each window whose lease has not ended, through the lease. The window's owner answers in the drain
that takes the ask, after every call the lease sent before it, and waits for nothing: a window
that draws no frame (a hidden one) answers as soon as one that does. `pointers`, `keys` and
`gesture` are what the window holds at that drain, and `input_queued` names the work still to
play: an `input.inject`, an act's input or an `input.release_actions` queued or playing, or an act
held for its target, whose request may have timed out. A client that needs what that work will
hold asks again once it has played; a lease that ends lets that work go unplayed with the
rest of what it holds (§2). A window that closes, or whose owner goes,
while it is asked answers `gone` or `shutting_down` and is left out of the answer, which a window
that closed never fails. A panic while the owner reads the record answers the ask `platform`, so
a reply dropped unsent means the owner went; any other failure, `busy` among them, fails the
request. `WindowHolds` is filled from the lease's record and the input it holds, each read by a
destructuring that names every field, so a kind of hold added to the record does not compile
until the answer says what it holds. It is the
instrument for five claims: what a call that timed out made, set or released (§4), what a test
left at its end (ADR-0400 §7), what a command or a model holds now, what `change` reads of the
lease (§3), and what a row leaves (Confirmation). A front end answers the question by calling
it and keeps no list of its own.

### §7. A front end whose caller outlives its connection

**`flui mcp`.** The adapter keeps at most two connections: an observer connection to the
app, opened by the first call; and a driver connection, opened by the first call that
`ClientRole::may_call` refuses an observer, and never under `--read-only`. One to the run
endpoint (ADR-0401 §4) and one for a wait are opened for the call and closed after it. A call goes through the
observer connection when an observer may make it and through the driver connection otherwise, so a
model that only reads, records or
measures leaves the driver's seat to a person. A role is never changed on a connection. The
adapter makes the calls in the order they came, on a thread that makes nothing but calls, the next after the last
one's answer, so a read on one connection follows an act on the other; whatever is no call is
answered while one is made. A connection that reaches another run than the one before it closes
the kept ones, so both are to one app. Its state is the sockets, the output directory and the
epoch of the run it last reached (§5).

- **A wait holds up no other call.** A conversation is answered one request at a time, so a wait over a
  kept connection would hold every call until it ends, among them the one that brings about what it waits
  for. A row of the group `wait` reads and leaves nothing: it goes over an observer connection of its
  own, on a thread of its own, once every call before it was answered, and those after it are made once
  the app says that it is queued. Two connections order nothing by themselves, and a wait counts no event
  from before it: a call after the wait could emit the event the wait is for before the app took the wait
  in, whose lease on the window is still to be opened. So a request may ask to be told
  (`"tells_queued": true`), and the app writes `{"queued": 7}` once, when the call stands in the inbox of
  its window's runtime. That inbox is one queue for every lease, so what any client asks of the window
  from then on is taken after it. The word takes the one turn in which the owner opens the wait's lease; an
  owner that takes none has the wait refused at `reply_timeout` (§4), whatever time the wait is for, and the
  calls behind it go on. A request answered without a window, or before the line was due, gets its answer
  alone. Another window has a runtime and an inbox of its own, so an act in one can still overtake a wait in
  another ([gaps](../gaps.md#a-wait-of-flui-mcp-can-miss-what-a-call-in-another-window-emits-once)). Rejected: a cursor the
  client hands to the wait, which needs a log of the events of every window kept for clients that may never ask; and
  several requests at once in one conversation, which gives up the order an act and a read behind it have
  (ADR-0288 §4). At most three are under way: a page's relay takes
  eight clients, `flui run` and the adapter keep two each, and one is left to a person. One past them is
  made when one ends, and lets those behind it by. Where no connection more is to be had and one is kept,
  the wait goes over that one, and is then a call like the others: over the one that reads, or, the one
  case where a call an observer may make goes over the driver's, over the one that acts while it is
  open. A wait never opens a driver connection. One whose
  app goes under it is made once more in the run that follows, unless it names a handle.

- A call on a broken connection dials again within its connect wait. A driver hello refused
  `not_driver`, retry `soon`, is dialed again until that wait ends, since the seat may still be
  held by the adapter's own earlier conversation, which a relay ends a little after the socket.
  The call is sent again when it repeats, or when another run refused it unlooked at (§4); otherwise
  its failure is returned.
- The first result returned on a connection that replaced one that broke opens with a text
  block and carries `_meta["dev.flui/connection"] = "replaced"`: the app released everything
  the earlier connection held (the kinds of `Hold`, listed from the vocabulary); when the
  adapter has a lane, the lane let go what it pressed before the result was returned (§4); and,
  where `session_holds` is listed, that it says what this one holds. When the epoch changed too
  it says that the app was replaced and every handle of the run before is refused. The text names only
  listed tools. The statement needs no record of what was held: §2 makes it true of every
  lease that ended, and the lane is the adapter's own.
- A client that restarts the server is not told. What tells it is the app: a hold's number
  from another conversation is `unknown_handle`, a handle of another run is `stale` by its mark, and
  `session_holds`, listed whenever a tool that can leave a hold is (§9), says what is held.
- **Idle.** A connection that has had no call for `--idle-timeout` (5 minutes by default,
  `never` to keep it) is asked `session.holds`, and closed when nothing is held and no input is
  queued (`input_queued`). One that holds
  something stays, since a model that paused the clock meant it to stay paused between its own
  calls. The timer stops while a call is outstanding on any connection and starts again at its
  answer; a call that arrives while the check or the close is under way waits for it and then
  dials. A close by this rule ended a lease that held nothing, so the next result says nothing
  of it, unless another run of the app answers: that one is said to have replaced the first.
- **`session.close`** is the adapter's own: it closes the two connections, which ends their leases and
  their trace, and answers. An app the adapter only attached to runs on; one that `app.launch` started (§9) ends. The next call dials
  anew, and its result says nothing of a connection replaced, since the model asked for that; one that
  finds another run of the app says so, as after the idle rule. The tool has no `keep_app`: a launched app ends with its server whatever the call says, so nothing could be kept for longer than that. A wait under way is on a connection of its own and goes on.
- **Traces.** Under `--traces <dir>` the adapter holds one connection, the driver's unless
  `--read-only`, and makes every call over it one at a time, a wait among them, so a trace
  ([ADR-0241](ADR-0241-driver-trace-format.md)) has a model's reads and acts in the order they were
  made, and the test written from it finds by a locator what the model named by a handle
  ([ADR-0497](ADR-0497-the-app-writes-a-locator-for-an-element-and-a-trace-holds-one-beside-the-handle-an-act-is-aimed-at.md)).
  A trace is of one application from its first command on, so each connection has its own,
  `<dir>/mcp-<n>.flui-trace`, named by a text block that opens the result of the call that made the
  connection, or the next result where that call was cancelled. The idle rule, which would go on in
  another, does not apply; between two calls the adapter takes what the app sends of the input it
  records, since a connection keeps a bounded number of its rows. That recording is left out of what
  `session_holds` says: no call of the model's left it.
- **A trace that fails.** A call whose connection cannot start its trace is refused, saying that it
  was not sent: the person asked for all of them. An app that goes meanwhile is dialed again, as
  one that is not there yet. A trace that fails later, on a full disk, ends there: the person and the
  model are told at once, and the calls go on without it.
- **The end.** Once the client closed the input, the calls it asked for go on being answered while
  each answer comes, and is read, within 1.5 seconds of the one before. One that takes longer is
  withdrawn (§4) and those behind it are not made; a trace is ended with its last call, and the
  server ends when the calls have, 2 seconds later at the most. A client that is gone, and a word to
  the process to end (Ctrl-C, on Unix `SIGTERM`, on Linux the end of the terminal), withdraw at once.
  The transport's client closes the input, waits and then kills the process, for a time of its own
  choosing, so a server that is quick to end is one whose traces are whole. Its connections end with
  it: a client that went without a word keeps no seat.
- **A client that does not read.** What the server writes waits for its client on a thread of its own,
  so an answer nobody takes holds up neither the server's end nor its trace's. It is not kept without
  end either: with two answers unread the next call waits, and with 64 the next message. The end of the
  input right behind the last message taken is heard all the same. Behind messages that wait it is
  not, and such a server ends when its process is told to, or once its client's process is gone.

A client other than the adapter keeps what it holds while it stays connected: the app cannot
tell a silent client from an absent one, and a process that is gone closes its socket. A
`Tester`'s leases end with the test, and a drive session's on `stop`. The adapter's caller, a
model, is the one that can go silent while its process lives, so the adapter alone has an idle
rule.

**`flui drive`.** A command connects as an observer for a row an observer may call and as the
driver otherwise, calls once and exits; a driver refused `not_driver` exits 1 with the error.

- Outside a drive session a command sends a row that plays, touches or makes a hold only when
  `change(params, None)` is `Passes`. A call that would set, make or release one is not sent:
  the command exits 2 with `not_supported`, capability `drive_session`, saying that the hold
  would end with the command. `flui drive call <method>
  --params <json>` is held to the same function, over parameters read as the row's type.
- `flui drive session start` runs in the foreground and holds, for its life, an exclusive lock
  on `flui-agent.drive.lock` (the session file's name, so that two session files in one directory
  have a session each), which the operating system frees when the process ends (`flock` on Unix,
  `LockFileEx` on Windows); a second start finds it held and exits 1. Under the lock it removes what
  a killed session left, opens one driver connection, binds a private endpoint as the run
  endpoint is bound (ADR-0401 §2) and writes `flui-agent.drive.json` by a rename: its endpoint, its
  token and the endpoint of the app it drives. The epoch of that app is in the hello it
  answers with, which is the app's with what its driver composes added. It is the file's one
  writer and its one remover: it removes the file, then lets the lock go, when its app connection
  ends (the app went or was replaced), on `session.close`, which is `flui drive session close` and,
  by its other name, `stop`, and on Ctrl-C. A `session.close` is answered once the session's
  connection is closed; the app ends its leases, and frees the driver's seat, as it reads that.
  It serves one request at a time for at most 8 clients that present its token, forwards each under
  an id of its own, and answers the app's answers unchanged. A request whose client went before its
  turn is not forwarded, nor is one whose turn has not come when the session ends: its client is
  answered `shutting_down`, with no effect. The call under way then is withdrawn (§4). `flui run`
  alone writes the session file.
- A command tries the lock shared, without waiting. When it gets it, no session lives, whatever file
  lies there, and the command runs as outside one. When it does not, the file names the session, and
  a command waits up to 2 s for one that is starting to write it; past that it is `busy`, retry
  `soon`, exit 1. A session over the app the session file names is called through however long it is
  busy: the command waits for its turn, under the lease set the session holds. A session over another
  app is one an earlier `flui run` in the project left behind: `session.close` ends it, and every
  other command goes to the app itself. A row the run serves (`app.reload`, `app.process`) goes to
  the run without a look for a session, since it is what tells why a starting session's app does not
  come. Every other row goes through a session but those whose hold is `recording` or
  `subscription`: their events come to the session's connection, where nobody reads them, so the
  command refuses them in a session as outside one, naming what does the work instead, and the
  session refuses them of any other client.
- A command that drives, and a session as it starts, asks again for half a second for a seat that is
  `not_driver`: the app frees the last command's a moment after that command ended.
- A sequence that leaves a contact down outside a session is refused before it is sent, so no
  press is turned into a press and a cancel.

### §8. Events and recordings reach a model as journals and files

- **No stream.** The adapter lists no tool for `events.subscribe` or `events.unsubscribe`,
  declares neither resources nor prompts, and opens no `subscriptions/listen` stream. MCP's
  filter carries list changes and resource updates only (`basic/patterns/subscriptions`,
  "Notification Filter"), so an app event would have to be a resource whose update the client
  reads back, and a server "holds no subscription state across reconnections".
- **Journals.** What an event announces is read from the journal it joins, with `since` and
  `max_entries` (ADR-0403 §4): `input.journal`, `window.log`, `window.announcements`. A frame
  is read from a perf span's report, a snapshot's change from the delta an act answers, a
  window's opening or close from `window.list`, a reload from its report. A model that must
  wait for one calls `wait.until`, a request the window holds to its timeout, and its client
  can withdraw it (§4).
- **A recording is a file.** The adapter is the recording's reader: its connection's sink appends
  each `recording.row` and `recording.native_line` to
  `<output-dir>/recording-<epoch>-<window>-<number>.jsonl`, which the reading thread opens new
  (`create_new`) the first time it routes a line that names the recording, the start's answer or a
  row, so no row precedes its file, and the rows of a start whose answer was withdrawn reach their
  file too. `recording_stop` answers the summary and a `resource_link` to the file. No row enters
  the model's context. The name is a function of the run's epoch, the window and the number that
  window gave the recording, so two windows, runs or adapters sharing a directory never write one
  file, and a stop answered `unknown_handle` after a redial still
  links the rows written before the connection went; the sink keeps an open file only for each
  recording of its connection, closed at the stop's answer or the connection's end. A file that
  exists already is not opened, and the stop's answer counts the recording's rows lost. A recording
  keeps no text for a model: the tool's schema has no `keep_text` and a call that names it is
  refused `invalid_argument`, unless the person started the server with `--keep-text`.
- **The connection's sink.** `flui mcp`, `flui record`, `flui perf record` and `flui run`'s two
  reporters read through `flui-driver`'s connection, and `crates/flui-cli/src/agent/client.rs`
  is deleted (§12). The connection takes its sink by value (`impl FnMut(Event) + Send`) and runs
  it on the reading thread, contained, for each event the app sends (a frame, a recording's
  row), before it reads the next line: a sink that blocks stops the reading, and the app closes
  the conversation at its bound (§4). An answer goes to its request's slot, so a caller waiting
  for a stop is answered however many rows arrive before it. A sink that panics loses the event
  it held, counted with the events dropped (`Driver::take_events`), and the next reaches it. A line
  the connection cannot read may have been an event, so it ends a conversation with a sink. The
  adapter's sink is the file append above; `flui record`'s writes the row to its output, holding
  at most 16 MiB of those that come before the command has read the header; a `Driver` built with none
  keeps `Events`, the ring of 1024 that drops the oldest and counts it.
- **A filter is refused when it can select nothing,** by a subscription and by a wait whose
  condition names it, however deep. An event sent unasked (`events.gap`, `recording.row`,
  `recording.native_line`), `app.reloaded` asked of a window and an event of another window are
  `invalid_argument`; an event this build emits nowhere (`window.opened`) is `not_supported`,
  naming the event as the capability. The vocabulary states which is sent unasked
  (`EventName::is_sent_unasked`), and the runtime's list of what it emits is the one a hello's
  capabilities name (`Capabilities::events`).
- **`window.announcement_added` is emitted** for each message after the frame whose update sent
  it, once, with the entry `window.announcements` has. What was said before the window was first
  handed to an agent is the journal's alone. A subscription to it keeps the semantics collected,
  as one to `window.snapshot_changed` does.

### §9. What a model may cause is what the person granted at start

```rust
// flui_driver::mcp
pub struct Grant {
    pub tiers: Vec<Tier>,            // --caps; `core` is always in
    pub only: Vec<String>,           // --tools
    pub except: Vec<String>,         // --exclude-tools
    pub authorities: Vec<Authority>, // --allow launch,files,references; os once a tool needs it
    pub keep_text: bool,             // --keep-text, of a recording a model asks for (§8); not built
    pub read_only: bool,             // --read-only: no driver connection
    pub idle_timeout: Option<Duration>, // --idle-timeout, 5 minutes; `never` is None
    pub traces: Option<TraceOptions>, // --traces; --keep-text is of them too, and --keep-captures
}
```

- A tool is listed when its tier is granted, its name passes `--tools` and `--exclude-tools`,
  the role may call its row (an observer's, under `--read-only`), and its row needs no
  authority or one that is granted. `session.holds` is listed besides whenever a listed row
  touches or makes a hold, whatever tier is granted, so a tool that can leave a hold comes with
  the one that says what is held. The list is a function of the grant and the table, the same
  on every connection and for the life of the process, in table order.
- The check is where the host is reached, not in the list. A `flui_driver::Driver` starts with every
  authority, since a person wrote the program or typed the command, and `Driver::restrict_to` leaves
  it those that were granted: the adapter calls it on each connection as it opens, and none comes back. A row
  whose `NEEDS` is not among them is refused `not_supported`, capability `authority.<name>`, before it
  is sent, and is left out of what the session says it can do, whichever front end asked. Without `os` the session has no lane, one attached to it
  included. The `os` path of a gesture is a parameter of a core row: with no lane it is
  refused `not_supported`, capability `os_input`, at the lane's seam for every row that plays
  input, and the listed schema of `via` leaves `os` out.
- The rows of the group `references` go over no connection: the adapter answers them from the project
  (ADR-0610 §6). One whose authority was not granted is not listed, and the adapter calls no tool it does not list.
- A person is offered the authorities a tool of the server needs, and no other. One granted where no
  listed tool needs it (`--allow files` without `--caps control`) is refused as the server starts,
  naming the tools that do.
- **`session.attach` is no tool, and `attach` is granted to nobody.** Which app a model drives is the
  person's to choose, when they start the server: `--session` names the file, and one server is of one app.
  A model that named an endpoint and its token would have read them somewhere, in a log or a file of another
  project, and could be led to another app by what one app shows. A model that needs a second app is given a
  second server, or starts one by `app.launch` under `launch`. The row stays the name of what a front end does
  when it is started: `flui drive` refuses it too, and names `--session`.
- **`os` waits for a server with a lane.** `flui mcp` opens none, so no listed tool needs `os` and `--allow os`
  is refused as any authority without a tool is. A real key is pressed by a test that opens a lane; what brings
  the lane to the server brings the flag.
- With no flag the server lists the core set, connects to the session it was started for, and
  reaches nothing but that app. `app.launch` moves from the core tier to `control` and needs
  `launch`; `window.log` takes its place, so the read the shipped server already lists stays
  listed. The core set is `audit.screen`, `element.locate`, `element.perform_action`,
  `element.press_keys`, `element.scroll_into_view`, `element.tap`, `element.type_text`,
  `session.close`, `wait.until`, `window.list`, `window.log`, `window.screenshot` and
  `window.snapshot`. Its gestures play input and none touches or makes a hold, so it lists no
  `session_holds`.
- **`app.launch`** starts the project the server was started in, and nothing else. Its schema has the
  `target` alone, a device as `flui devices` names it: a model names no program and no arguments. The
  adapter asks its host (`flui_driver::mcp::Host::launch`), and `flui mcp` starts `flui run --agent`
  as a process of its own, so a launched app has what a person's has: a reload, `app.process`,
  `app.explore`, and every device that command runs on. The driver starting a built program itself was
  the other way, and gives none of these.
  - The answer comes once the app serves its first connection, with the windows it shows, or says why
    it does not: a build that fails answers `platform` with the compiler's errors, the first 8 KiB of
    them, or the last 20 lines of what it wrote where no line is an error,
    and leaves nothing running, so the model mends the source and asks again. An app that builds
    and ends as it starts answers how its process ended and the last lines it wrote. One whose process
    runs, or is on a device, has two minutes.
  - It replaces no app. One that answers, a person's or this server's, is `busy`, `retry` `never`. So is
    the project whose other `flui run --agent` still builds or whose app crashed: each run holds a lock
    beside the session file, `flui-agent.lock`, a person's shared (one started beside a model's
    takes it as that one ends) and a model's alone
    (`flui run --for-model`), which the operating system lets go with the process. A run this server
    started before is ended first.
  - The app belongs to the server: `session.close` ends it, and so does the server's end. The run is told
    by the end of its input, which every system has, and ends the app itself: one on a phone or a
    simulator is no process of this machine's. It has 12 seconds, and what is left of its process tree
    then is killed. The server's own end waits two seconds, and a killed server for nothing: an app on
    this machine ends then too, and one on a device may run on.
- `app.reload` needs no authority: it reaches only the run endpoint of the session's own
  `flui run`, which makes the same build on every save. It is in `control`, destructive and
  open-world.
- `flui drive` holds every authority, since a person typed the command; OS input is still
  announced, with its grace period and `--yes` (§4).

### §10. The MCP adapter

This restates ADR-0238 §9 whole. The Rust front end (`flui_testing::Tester`, ADR-0400),
`flui drive` and `flui mcp` call the same methods. Each method has a tier; MCP lists a core
set of at most 13 tools by default (§9) and the rest behind `--caps` groups (`control`,
`input`, `inspect`, `pixels`, `record`, `perf`, `audit`, `explore`, `layout`, `vision`, the
last holding coordinate targets). After an action the reading is a snapshot delta by default;
the full outline and none are options. The adapter mints no handle and holds none; what it
keeps is in §7.

- **Tools.** One tool for each listed row, named `group_member` (ADR-0403 §7), with the
  parameters' schema and an output schema that is the row's output or the error object, except where the
  output holds elements ([ADR-0486](ADR-0486-a-tool-answers-a-model-in-lines-of-elements-and-an-image-in-window-points-within-a-budget.md) §1).
- **Hints.** All four are written on every tool, each from the row:

  | Hint | True when |
  |---|---|
  | `readOnlyHint` | the effect is `read_only` and the row leaves nothing |
  | `destructiveHint` | the call may change the app (ADR-0486 §3) |
  | `idempotentHint` | the effect does not change the app and the row leaves nothing or plays a hold |
  | `openWorldHint` | the call may change the app (ADR-0486 §3) |

- **Results.** Elements are the lines of their outline, within a budget (ADR-0486 §1). Any other
  output is the result's `structuredContent` and its serialized form a
  text block; a screenshot adds image content whose pixels are the window's points (ADR-0486 §2); a
  recording's rows are a `resource_link` (§8).
  A method's error is a result with `isError: true` and the error object. An unknown or
  unlisted tool and a malformed request are JSON-RPC errors.
- **Cancellation.** `notifications/cancelled` names a request the adapter is serving: the
  adapter sends `cancel` for it and no response (§4).
- **Revisions.** The adapter serves both eras on stdio (`basic/versioning`, "Backward
  Compatibility"). A request that carries the per-request `_meta` is served under 2026-07-28,
  and `server/discover` is answered. An `initialize` request selects a handshake revision
  (2025-11-25, 2025-06-18, 2024-11-05) for the life of the process: the one it asks for, or else
  the newest before it, which its client knows as well. 2025-03-26 is answered 2024-11-05: it
  alone requires a server to take several messages as one array. A per-request version the
  adapter does not serve is answered `UnsupportedProtocolVersionError` (-32022) with the
  supported ones. The tools, their hints and their results are the same in both eras, and the
  adapter's state in neither is an MCP session: what a call leaves is the app's, under the
  adapter's lease, named by an explicit number and by `session.holds`, as "Stateful Tools" asks.
- **A call that takes long.** A client that gives a call a `progressToken` is told every two seconds
  that the call goes on, or which call it is behind (`notifications/progress`, its number the
  seconds since it was asked for): some clients end a call they hear nothing of. No
  such line is written while the client left another unread, so none pile up.
- **Not used.** The Tasks extension, `input_required` and `subscriptions/listen`: no tool
  outlives its request, and each would be state of the adapter that a redial has to account
  for. A task would also answer a wait at once, and a model waits in order to go on only when it is
  over; what a long call must not do is hold up the others, and §7 sees to that.

### §11. The questions the driver spec's CLI and MCP task asks

| # | Question | Answer |
|---|---|---|
| 1 | Who owns what a call leaves; what orders a release against a queued call and two holders | The window's runtime, under the caller's lease (§1). The end is a command behind the lease's own calls and ahead of the next driver's open; an open is admitted only when delivered; a window has one driver lease, so the clock and input have one holder; the build status is the window's one value, cleared by the end of the lease that set it; holds are read, not restored, and a write reaches the frame in its turn (§1, §2) |
| 2 | What a row says; which timeouts are retried and which calls sent again | `leaves` and `needs` as columns and `change` as a function of the parameters and the lease's holds, whose declaration and reach the compiler checks and whose effect a table test checks; `clock.set` stays one row (§3). One predicate, `repeats`, true only for a call that changes nothing and passes or sets, with ADR-0238 §5, ADR-0288 §4 and ADR-0395 §4 restated; a request the client stops waiting for is withdrawn, and runs only when the owner had taken it (§4) |
| 3 | A front end that redials | It says the connection was replaced and that everything it held was released, which §2 makes true with no record of holds; `session.holds` answers what is held now; a handle a front end shows carries a mark of its run and the hello names the epoch; a request of another run is `stale`; neither front end sends a call naming a handle of a replaced app (§5, §6, §7; ADR-0502) |
| 4 | A front end that connects for each command | It sends a holding row only when the call passes; anything else needs `flui drive session`, whose file is written and removed only under its lock; a read connects as an observer and leaves the seat alone (§7) |
| 5 | Events and recordings over MCP | Journals read with `since` and a recording as a linked file named for its run, its window and its number; no `subscriptions/listen`, no resources, no prompts, so nothing is listened to across a redial or an `events.gap`; a filter that can select nothing is refused; the connection hands each line to its sink and keeps none (§8) |
| 6 | What a model may cause | `app.launch` needs an authority and is off with no flag, `session.attach` is no tool, a lane's rows and the `os` path need `os`, checked at the driver's seam; `app.reload` is in `control`; a recording keeps no text without `--keep-text`; a model that only reads takes no driver's seat (§7, §8, §9) |
| 7 | Hints | Each from the row's effect, `leaves` and `needs`; all four always written (§10) |
| 8 | Revisions | Both eras on stdio; another version is answered with the supported ones (§10) |
| 9 | Observers' recordings, and who counts | At most 6 of a runtime's 8, counted by the runtime from its lease tables, since a lease states its role; observers hold at most 7 of a window's 8 leases (§1) |
| 10 | The schema | This record breaks the protocol. ADR-0403's respelling shipped alone as 0.43, so each section of this record ships in the version that builds it, under that version's own `BREAKING` entry (§1 as 0.45; §6, which adds a row and its types and breaks nothing, as 0.46 with no entry; §3's `leaves` and `needs` and the `Hold` and `Authority` unions they name, which break nothing, as 0.48 with no entry; §5's epoch and numbers as 0.56, with a count of the runs that ADR-0502 took out again; §4's `cancel` line, which breaks nothing, as 0.64 with no entry): `HelloReply.epoch` is a required field, a request line may carry `epoch` (§5), a client may send a `cancel` line, a subscription's filters name one window, `recording.stop` and `events.unsubscribe` name their window, `session.holds` is a row, `Hold` and `Authority` are new unions, `leaves` and `needs` are new fields of each method in the schema, and `app.launch`'s and `window.log`'s tiers change, which the golden schema records (`tests/wire_schema.rs` writes each method's `tier`). No value joins an existing closed union: no error code and no handle kind is added, a request withdrawn unrun is a `timeout` with no `effect`, and the hold numbers stay JSON numbers, now a `uint32` of at least 1 in the schema. A later kind of hold is a value added to `Hold`, weighed by ADR-0342 in the record that brings it |

### §12. What this record replaces

Each record below is superseded by this record for what is named, and carries
`Superseded-by: ADR-0421` for that part. The change that builds the section in parentheses moves
every user listed with it.

**Records superseded.**

- ADR-0095 §3's sentence that an action that times out stays queued and runs at the next drain, and
  ADR-0176's that a mutating request that times out remains queued (§4).
- ADR-0238 §5 whole, with the sentences ADR-0395 and ADR-0400 superseded in it, restated in §4
  here; and §9 whole (§10).
- ADR-0239 §5's first sentence, "The connection owns what it pressed" (§1, §2).
- ADR-0288 §4 and §8 whole (§4, §2). In §9: that what a sequence leaves held belongs to an
  `InputLease`, that the window takes input "through a lease only" and answers it
  `invalid_argument` through `AgentWindow::call`, that a dropped lease is recorded on the
  port and counted before the drain, and that a `Session` holds one lease for each window it
  injected into (§1, §2). In §11 (`:258`): that the window's `AgentWindow::record` starts a
  recording, that its number is the connection's, that the connection going removes the tap,
  and the bound of 4 for each connection (§1, §5). How input plays and what a recording holds
  stand, and so does §3, which §2 here follows for the owner's wake.
- ADR-0395 §2's sentence that the window draws the latest report, and §4 whole (§1, §4). Of
  the three tests its Confirmation names for §4, `a_timed_out_call_is_resent_only_when_it_leaves_the_app_as_it_was`
  and `a_call_whose_connection_broke_goes_again_only_when_it_leaves_the_app_as_it_was` are
  renamed for `repeats` (below), and `a_report_past_its_deadline_may_be_sent_again` stays; so
  does `codegen_marks_what_it_cannot_write_and_writes_the_main_window_as_the_tests_own`, whose
  generator reads `repeats`.
- ADR-0401 §2's sentence that a client that goes leaves its reload to run (§4).
- ADR-0402 §1's "leases counted and released" and "the recordings swept" in the drain's list,
  which read "a lease's open and end" (§2).
- ADR-0403 §3's core set and `app.launch`'s tier; §5's decision that a filter for an event
  nothing emits is accepted and selects nothing; §7's last sentence (§8, §9, §10).
- ADR-0410, wherever it lets a window give more than one lease that holds input (§1): the
  sentence "A window gives out any number of leases (`AgentWindow::input_lease`)"; the problem
  statement's "whichever lease it plays through" and "another lease's cancel" (`:37`, `:41–42`);
  option 3's "across sources and leases" (`:61–63`); the rows of §2's table for another lease's
  release, drop or cancel (`:132–136`); and its Confirmation's
  `the_agents_device_carries_one_gesture_across_the_leases_of_a_window` (`:195–196`), which
  reads "across the sources of a window's one driver lease, and across two driver leases in
  turn". Option 2's cons (`:215–223`) state why the device owns the gesture, which stands: the
  device carries it across sources, a host with no lease and the window's own end of its record.

**Records that name a replaced form**, rewritten to the window lease (§1, §2): ADR-0095:45 and
`crates/flui-view/ARCHITECTURE.md:869` (`AgentWindow::call` as the one way in); ADR-0400:238,
:265, :446 ("the window's input lease"); `crates/flui-runtime/ARCHITECTURE.md:1077`,
`:1155–1156`, `:1171–1211` (the leases that share the agent's device), `:1212–1215`, `:1315`,
`:1347`, `:1355`, `:1441`, `:1505–1519`; `crates/flui-testing/ARCHITECTURE.md:187`, `:217`,
`:426`, `:453`; `docs/testing.md:25`, `:1514`; `docs/plans/specs/flui-driver/design.md:898`,
`:922`, `:1058`, `:1139`; [`docs/plans/specs/testing-platform/tasks.md:690` at `0afed8f`](https://github.com/vanyastaff/flui/blob/0afed8f2c168909e9a0a9becab176b2778480a87/docs/plans/specs/testing-platform/tasks.md#L690);
`changelog.d/claude-project-thread-vksl9w.md:138`, whose `InputLease` is added and removed
before a release. ADR-0151:111 and :635 name `flui-platform`'s callback `InputLease`, another
type, and stay.

**Code that names a removed form** (`AgentWindow::call`, `subscribe`, `record` and
`input_lease`, `InputLease`, `AgentEvents` and `AgentRecording` as a hold's reading end,
`LEASED`, `count_released_leases`, `release_counted_leases`, `released_count`,
`sweep_agent_recordings`, `Recordings`, `Recorded`, `Subscriptions`, `Subscribed`, and
`AgentSide`'s `count_released_leases`, `after_drain`, `serve_window_call`, `subscribe`,
`record`, `end_recordings_of` and `end_all_recordings`, which become `open_lease`,
`serve_lease_call`, `end_lease` and `end_leases_of`), moved by §1 and §2:
`flui-view`'s `src/dev_agent.rs` (with its test
`an_input_lease_carries_its_calls_and_is_released_when_dropped`) and `src/__runtime.rs`;
`flui-runtime`'s `src/agent/{dispatch,session}.rs`, `src/input_lowering.rs`,
`src/presentation.rs` and `src/ui_runtime/{agent,agent_events,agent_gesture,agent_held,
agent_input,agent_perf,agent_record,agent_serve,agent_side,commands}.rs` (`commands.rs:658`,
`:771`); `flui-testing`'s `src/tester.rs` and
`src/scenario/{headless,gesture,held_pointer,in_process,tester}.rs`; `flui-driver`'s
`src/connection/in_process.rs`; the comment at `flui-protocol`'s `src/input.rs:257`. The tests
that ask a window directly ask through a `WindowLease`: `flui-runtime`'s
`src/dev_agent/tests.rs`, `src/ui_runtime/tests/{agent_act_read,agent_admission,agent_audit,
agent_events,agent_inspect,agent_locate,agent_perf,agent_environment,agent_semantics,agent_wait,
build_overlay,frame_clock_segment_gate,hot_reload_recovery,pump_transaction}.rs` and
`tests/contracts/{agent_act,agent_gesture_composition,agent_gesture_unwinding,agent_gestures,
agent_input,agent_log,agent_rig,announce,input_lowering,settledness}.rs`, and `flui-testing`'s
`tests/{scenario_frame,scenario_window,settledness,tester}.rs`. Of them,
`tests/contracts/agent_input.rs:1131` and `agent_gestures.rs:3297` open a second lease that
holds input in one window: the first is rewritten as ADR-0410's row above reads, the second
plays its other lease after the first has ended. The comments of
`crates/flui-cupertino/tests/button.rs` and `crates/flui-material/tests/{drawer,
tab_bar_view}.rs` are rewritten, and `flui-sdk`'s `tests/surface.rs` gains `WindowLease`.

**Tests whose expectation changes** (§4, §9). `flui-driver`'s
`a_timed_out_call_is_resent_only_when_it_leaves_the_app_as_it_was` (`src/connection/mod.rs`)
becomes `a_timed_out_call_is_resent_only_when_it_repeats`: it pinned `changes_app` alone, which
retries a start into a second hold and a stop into a lost report. The adapter holds the same rule
in `flui-driver`'s `a_read_goes_again_on_the_connection_that_replaces_a_broken_one` and
`an_act_that_may_have_run_is_not_made_again` (`tests/mcp.rs`). `flui-protocol`'s
`the_core_set_is_the_thirteen_tools_mcp_lists_by_default` lists `window.log` for `app.launch`.
`flui-cli`'s `tests/cli_agent.rs` (`an_agent_reloads_the_app_through_the_run_that_started_it`,
`mcp_without_a_running_app_says_how_to_start_one`,
`an_agent_reads_and_taps_the_app_run_with_agent_through_mcp`,
`mcp_reaches_an_android_app_through_its_forwarded_port`) and `tests/cli_live_agent.rs` call
the adapter's tools by their method names: `flui_windows` is `window_list`, `flui_read`
`window_snapshot`, `flui_locate` `element_locate`, `flui_act` `element_perform_action`,
`flui_wait` `wait_until`, `flui_motion` `clock_set` and `flui_reload` `app_reload` under
`--caps control`; `app_process` is already the adapter's name for `app.process`.

**`crates/flui-cli/src/agent/client.rs` is deleted** (§8), and each user moves:

| User | What replaces the client |
|---|---|
| `agent/mcp.rs`, the shipped server | deleted, with its seven `flui_*` tools, `window_log` and `app_process`; `flui mcp` (`commands/mcp.rs`) serves `flui-driver`'s `mcp` adapter (§7–§10) |
| `agent/build_report.rs`, `agent/reload_outcome.rs` | `flui-driver`'s connection as an observer; the reload events reach `reload_outcome`'s sink |
| `agent/record.rs`, `commands/record.rs`, `commands/perf/record.rs` | `flui-driver`'s connection as an observer, whose sink writes each row to the command's output |
| `agent/listener.rs`, the tests of `agent/supervisor.rs` (`:569`) and `agent/browser/tests.rs:384` | `client::name` gives way to `flui-driver`'s `local_name` (`src/connection/socket.rs:552`), made public, so one function spells an endpoint for the side that binds it and the side that dials |
| `agent/mod.rs:15`, `:28` | the module's doc and declaration |

The shipped server's tool names are rewritten to the adapter's wherever they are taught:
`crates/flui-cli/README.md:209`, `:290–336`; `src/main.rs:258–260`, `:279`, `:565`;
`src/commands/run.rs:2453`, `:2972`; the `flui-drive` skill a new project gets
(`crates/flui-cli/src/templates/skills/flui-drive/SKILL.md`); the `flui mcp` section of
`crates/flui-cli/ARCHITECTURE.md:674`; `.github/workflows/nightly-platforms.yml:51`;
`docs/plans/specs/release/tasks.md:45`, `:96`; `docs/gaps.md:697–698`, whose entry closes;
and TP18 of `docs/plans/specs/testing-platform/tasks.md`.

**The driver spec** (`docs/plans/specs/flui-driver/`):

- R28's "None can do what the others cannot" reads: "Each can do what the others can, but
  where its medium cannot keep a hold: MCP lists no tool for a row whose `leaves` names
  `subscription`, and `flui drive` outside a drive session refuses a call that would set, make
  or release a hold (ADR-0421 §7, §8)."
- R28a's core set reads "13 tools enough to read, locate, act, type, wait, take a screenshot,
  read a window's log and audit a screen; starting a process needs `--caps control` and
  `--allow launch`", and its "Every method stays reachable from MCP" reads "Every method but a
  row whose `leaves` names `subscription` stays reachable from MCP, a row that needs an
  authority once the person grants it".
- R29's "Handles are explicit and expiring, never session state inside the MCP connection"
  reads "Handles are explicit and name the run that minted them; the adapter keeps no state of
  the MCP connection: what a call leaves is the app's, under the adapter's lease, named by its
  number and by `session.holds` (ADR-0421 §5, §6, §7)", and its refusal of an older revision
  goes (§10). R29a goes: this record is the one it asks for. R30's "without a daemon" holds
  for every call that leaves nothing or plays a hold, and its "handles stay valid across
  commands" holds while the app runs: a handle of an app `flui run` replaced is `stale`.
- FD17's Changes gain `--allow`, `--read-only`, `--keep-text` and `--idle-timeout` on `flui
  mcp`, and `flui drive session start|stop` with its `flui-agent.drive.json` and `flui-agent.drive.lock`.
  Its Done-when reads: the coverage tests show every method has a typed subcommand and is
  reachable as an MCP tool under some tier and grant, but the rows whose `leaves` names
  `subscription`, which the test derives from `LEAVES` over the table, not from a list of
  names; `tools/list` without `--caps` lists only the core set; an MCP stdio round trip
  launches a headless-capable example under `--allow launch`, locates, taps and asserts; `rg`
  finds no `flui_windows`, `flui_read`, `flui_locate`, `flui_act`, `flui_wait`, `flui_motion` or
  `flui_reload` outside `docs/adr/`; `crates/flui-cli/src/agent/client.rs` and `mcp.rs` are
  gone; a handle one command printed is taken by the next while the app runs and refused
  `stale` once `flui run` replaces the app.

### Consequences

- Good, because a client that goes leaves nothing in the app: a frozen clock, a stale build
  chip, a span, a tap and a pressed key end in one owner turn, whichever way the connection
  ended, and a clock let go runs at once.
- Good, because no order of two clients' events needs a rule: the inbox orders them.
- Good, because a front end holds no copy of the app's state, so none can be stale.
- Good, because the dispatcher's list of leased method names, the port's released list, the
  count before the drain, the conversation's maps of recordings and subscriptions, the
  background retry of a subscription and the recording sweep are deleted.
- Good, because a retried start no longer makes a second recording, a stop no longer loses its
  report, a request a client gave up on runs only when the owner had already taken it, and a
  reference from a replaced app is refused where it was taken for another node.
- Good, because a model's default list reaches one app and starts nothing, and a model that
  only reads leaves the driver's seat free.
- Bad, because every command of the inbox takes a place, on the signal-write and accessibility
  paths too: one compare-and-swap.
- Bad, because a lease is asked for and answered before the first call to a window.
- Bad, because every handle a model or a shell reads is five characters longer (ADR-0502), and the
  Rust front end and the other two spell a handle differently.
- Bad, because a command that sets a clock rate or starts a span needs a second process, and a
  drive session leaves a lock file beside the session file.
- Bad, because a model cannot follow an event as it happens: it polls a journal or waits.
- Bad, because a subscription follows one window: a client follows a window that opens later
  by reading `window.list`.
- Bad, because a client that restarts the server learns of the loss only from the app's
  answers to its next calls.
- Bad, because `flui run`'s build status goes when `flui run` does, and comes back only with
  its next report.
- Bad, because a host whose random source fails serves no agent.
- Bad, because what a lane pressed through the operating system is the front end's process's,
  outside the lease and `session.holds`: the lane lets it go on every exit but a kill of that
  process (§4), and the change that builds §9 adds a row to
  `crates/flui-native/platform-parity.toml` stating what each lane leaves when its process is
  killed.
- Neutral, because one driver is still one: `flui mcp` and a `flui drive` that acts cannot
  both drive, and the second is told `not_driver`.

### Confirmation

Every test below is to be written by the change that builds its section, except where a row
names one that exists.

| Rule | Held by |
|---|---|
| A window's hold has one home, and an app subscription is the conversation's one other client state | the compiler: `Leases`, `ObserverHolds` and `DriverHolds` keep a window's holds and the release names each of the last two with no `..`; `Session::app_subscriptions` is the conversation's one other field of it; `an_app_subscription_holds_nothing_in_a_window_and_ends_with_its_conversation` |
| An observer holds no input, no clock rate, no dialogs and no emulation | the compiler (`ObserverHolds`), and `flui-protocol`'s `const` assertion that a row whose hold is `input`, `clock`, `dialog` or `emulation` changes the app |
| A lease's end releases everything in one owner turn | `flui-runtime`'s `a_lease_end_releases_every_hold_in_one_owner_turn`, a lease holding one of each kind, the overlay it set included, and another lease's overlay left drawn |
| The end follows the lease's calls and precedes the next driver's | `a_lease_end_runs_after_every_call_the_lease_sent`; `a_new_driver_finds_nothing_the_last_one_held`, with the second driver's open and call enqueued before the owner's next turn |
| A lease takes none of the inbox's 256 places, a runtime keeps an end place for each of at most 256 leases, and an end always has room | `a_runtime_admits_as_many_leases_as_it_keeps_end_places_for`: 257 windows open, 256 leased by drivers, the 257th open refused `busy`, the inbox still admits 256 commands and refuses the next, and an ended lease's place admits the open again; `a_lease_end_is_admitted_into_a_full_inbox`, after which the inbox admits its 256 commands again and refuses the next; `a_steady_stream_of_commands_allocates_nothing_in_the_inbox`; `sending_a_command_allocates_nothing_for_its_place` |
| A conversation keeps no lease of a closed window | `a_conversation_drops_the_lease_of_a_closed_window`: 300 windows opened, called and closed through one conversation, and its map holds at most one entry; `session_holds_leaves_out_a_window_that_closed_while_it_was_asked` |
| An open whose asker went is not admitted | `an_open_whose_asker_went_is_not_admitted`, with the next driver's open already behind it in the inbox |
| One driver lease for each window, read by the owner, and observers cannot take its place | `a_second_driver_lease_is_refused_until_the_first_ends`, a wire driver against an in-process connection; `a_window_full_of_observers_still_admits_its_driver` |
| A panic in one release keeps nothing else held, and a lease's end never unwinds | `a_panic_in_a_release_still_releases_the_rest`, over two contacts and two kinds, and at two points, the first kept; `a_wake_that_panics_ends_every_lease_of_the_conversation`; `a_lease_dropped_while_another_unwinds_does_not_abort`, two leases dropped by a conversation's close under a panicking wake |
| A conversation ends its leases before it frees its seat | `a_conversation_ends_its_leases_before_it_frees_its_seat`, by its client and by `close` |
| A close, and the runtime's drop, end the leases before they answer the readers they leave | `a_close_ends_a_recording_with_its_end_row_and_answers_a_parked_wait`, over a close and a runtime's drop |
| The clock and the build status are read from the leases, and a write reaches the frame in its turn | `the_clock_runs_at_its_own_rate_once_its_lease_ends`, which asserts the frame demand the end marked and pumps nothing by hand; `a_clock_set_marks_a_frame_in_the_turn_it_is_served`; `a_report_takes_the_build_status_from_the_lease_that_held_it` |
| The lease table is reached only through `AgentSide` | the reader rule of ADR-0402; the `size` job's counter lines in `perf/size.toml`, on a full-lane run of the branch (`gh workflow run CI --ref <branch>`) |
| Recordings and leases are counted from the lease tables | `observers_hold_six_of_a_runtimes_recordings_and_a_driver_finds_a_place` |
| A window's subscription is one hold of one lease | `a_subscription_is_one_hold_of_one_lease`: a filter naming another window is refused, one naming none is resolved once, a window at its bound refuses the caller and is not asked again, a number another lease of the window holds is `unknown_handle`, and an app's subscription counts against `Limits::subscriptions`; `an_app_subscription_ends_by_its_number_and_an_unknown_number_is_unknown_handle` |
| A recording's rows reach its lease's stream whatever became of its start's answer, and its summary is its tap's | `a_recording_whose_start_was_withdrawn_still_writes_to_its_stream_and_is_listed`; `a_stop_names_its_window_and_answers_the_taps_summary` |
| A row declared to leave nothing keeps no state, and a hold is made only by a row declared to make | the compiler (a handler is handed `LeaseHold` of the kind its row names, and no other kind has its operations; `Touch` has no `Makes`); `flui-protocol`'s `every_row_states_what_it_leaves`, over `for_each_method!` |
| A handler leaves what its `change` says | `every_holding_row_leaves_what_its_change_says`, the `session.holds` delta of each row for each change it can return, from an empty lease and from one that holds every kind (a sequence that lifts a held key included), a refused call included of each kind whose handler can refuse one: in `flui-runtime` for the agent's rows and in `flui-driver` for a `Driver` row; `flui-runtime`'s `an_act_stopped_mid_play_lets_go_of_what_it_pressed` and `an_act_cut_short_keeps_what_its_lease_held_before_it`, a failure part of the way |
| A request is withdrawn when its client stops waiting, and runs only when the owner had taken it | `flui-runtime`'s `a_withdrawn_request_the_owner_had_not_taken_never_runs`, a tap and a `clock.set` release among them, answered with no `effect`; `a_withdrawn_request_the_owner_had_taken_runs_and_says_it_may_have`; `a_request_whose_client_went_before_the_owner_took_it_never_runs`; `a_request_withdrawn_before_its_turn_is_answered_at_once`; `withdrawn_requests_count_against_the_queue_until_the_owner_takes_them`, a cancel and resend loop that never holds more than `Limits::queue` commands; `a_cancelled_wait_frees_the_conversation_for_the_next_request` |
| A call is sent again only when it repeats, at each of the five readers, or when another run refused it unlooked at (ADR-0502 §3) | `flui-protocol`'s `a_call_repeats_only_when_it_changes_nothing_and_passes_or_sets`, over the table with parameters of each change; `flui-runtime`'s `a_start_past_its_deadline_is_made_when_it_is_asked_again` and `a_stop_past_its_deadline_keeps_its_report`; `flui-driver`'s `a_timed_out_call_is_resent_only_when_it_repeats` and `a_call_the_agent_leaves_unanswered_is_asked_again_only_when_it_repeats`, through each of the driver's paths; the MCP adapter's `a_read_goes_again_on_the_connection_that_replaces_a_broken_one` and `an_act_that_may_have_run_is_not_made_again`; `flui-testing`'s `an_in_process_timeout_answers_by_repeats`; `flui-driver`'s `codegen_writes_a_call_that_does_not_repeat`, a `recording.start` written and a read left out, and `codegen_does_not_send_a_call_whose_recorded_parameters_are_not_this_protocols`; ADR-0395's `a_report_past_its_deadline_may_be_sent_again` and `codegen_marks_what_it_cannot_write_and_writes_the_main_window_as_the_tests_own`, which exist and stay |
| What a call after a wait brings about is not missed | `flui-runtime`'s `an_act_asked_once_a_wait_is_queued_emits_what_the_wait_is_for` and `a_request_that_did_not_ask_or_needs_no_window_is_only_answered`; `flui-driver`'s `a_call_after_a_wait_is_made_once_the_app_queued_the_wait` |
| A client's cancel reaches the request it names, and its caller waits a moment at most | `flui-runtime`'s `a_cancel_that_comes_too_late_changes_nothing`; `flui-driver`'s `an_interrupt_withdraws_the_call_under_way_and_refuses_the_ones_after_it`, `a_call_over_a_page_is_withdrawn`, `a_wait_in_this_process_ends_as_its_caller_stops`, `a_budget_that_ends_withdraws_the_call`, `a_cancelled_request_is_not_answered` and `a_call_cancelled_while_no_app_answers_is_never_made`; `flui-cli`'s `ctrl_c_withdraws_the_commands_request_and_exits_130`, `an_answer_that_crosses_ctrl_c_is_printed_and_exits_130`, `a_command_told_to_stop_does_not_wait_for_its_reader`, `a_drive_session_forwards_a_cancel_only_for_its_clients_own_request`, `a_drive_session_withdraws_the_call_of_a_client_that_went`, `an_interrupted_drive_session_does_not_wait_for_a_call_that_goes_on` and `a_reload_nobody_waits_for_is_made_only_when_the_loop_had_taken_it` |
| A wait holds up no call after it, and is asked for after those before it | `flui-driver`'s `a_wait_holds_up_no_call_after_it`, `a_wait_is_asked_for_in_its_turn`, `a_wait_too_many_lets_the_others_by`, `a_wait_an_app_has_no_room_for_is_a_call_like_the_others`, `a_wait_goes_over_the_connection_that_acts_where_it_is_the_only_one`, `a_wait_that_lost_the_connection_that_acts_takes_no_seat`, `a_wait_made_anew_is_made_before_the_calls_after_it`, `a_wait_outlives_a_restart_of_the_app`, `a_wait_that_finds_another_run_leaves_no_connection_to_the_one_before`, `a_wait_does_not_make_the_other_connections_idle`, `a_wait_does_not_keep_the_server` and `a_trace_holds_a_wait_where_it_was_made`; `a_wait_reads_and_leaves_nothing`, over the table |
| A client hears that a call goes on, no faster than it reads | `flui-driver`'s `a_client_is_told_that_a_call_goes_on` and `a_client_that_left_is_not_told_that_a_wait_goes_on` |
| A server whose client leaves, or that is told to end, ends its traces whole | `flui-driver`'s `a_client_that_leaves_during_a_long_call_leaves_a_whole_trace`, its three ways of leaving, `a_client_that_reads_no_more_leaves_a_whole_trace`, `each_answer_to_a_client_that_left_is_waited_for_anew` and `a_call_that_does_not_end_does_not_keep_the_server`; `flui-cli`'s `a_server_told_to_end_ends_its_trace` and `a_server_whose_client_reads_nothing_ends_as_it_is_told` |
| What a client does not read is bounded | `flui-driver`'s `a_client_is_read_no_further_than_it_reads`, 200 requests written and none of the answers read, and `a_call_waits_for_the_answers_before_it_to_be_read` |
| A request of another run is refused, and no call naming a handle of a replaced app is sent | `flui-protocol`'s `a_run_answers_only_requests_meant_for_it_or_for_none`; `flui-runtime`'s `a_request_meant_for_another_run_is_refused_before_its_method_is_looked_up`; `flui-cli`'s `a_request_meant_for_another_flui_run_reaches_nothing`, on the run endpoint; the tests ADR-0502 names, for `flui mcp` and `flui drive` |
| Each host draws its epoch from its own source, a new one for each serving | a reader, for the source a host passes (the compiler holds only that an `Epoch` comes from a source or from its text); `flui-protocol`'s `a_zero_is_drawn_again_and_a_source_that_gives_no_run_gives_no_epoch`; `flui-app`'s `each_run_names_an_epoch_of_its_own`, `an_agent_attached_again_is_another_run` and `an_app_with_no_source_of_random_numbers_serves_no_agent` on a native host; `flui-testing`'s `each_headless_service_is_a_run_of_its_own`; the page's source is run in no test (`docs/gaps.md`) |
| A hold's number is never reused in a run, and stays below 2^32 | `a_windows_number_names_one_hold_for_the_windows_life`; `an_app_subscriptions_number_names_one_subscription_for_the_services_life`; `a_hold_number_is_minted_below_two_to_the_thirty_two` and `an_app_that_gave_every_subscription_number_refuses_the_next`, each mint started at its end |
| `session.holds` answers the lease's record | `session_holds_lists_what_each_lease_holds`, after one call of every holding row |
| A redial is said once, from no record, and names only listed tools; an idle connection lets go only what holds nothing | `flui-driver`'s `a_read_goes_again_on_the_connection_that_replaces_a_broken_one`, whose second result says nothing; `a_cancelled_call_does_not_swallow_what_was_lost`; `a_replaced_app_is_said_once`; `session_holds_is_listed_with_every_tier_that_can_leave_a_hold`, over each tier alone; `a_seat_that_is_taken_is_waited_for`; `an_idle_connection_that_holds_nothing_is_closed` and `an_idle_connection_that_holds_something_is_kept`; `a_long_call_does_not_make_the_other_connection_idle`; one thread that both closes and calls (`mcp::calls`), so a call that arrives as the idle close runs dials after it; `the_server_ends_soon_after_its_input` |
| The adapter reads as an observer and takes the seat only to act | `flui-driver`'s `a_read_observes_and_an_act_drives`; `the_grant_decides_what_is_listed`; `a_grant_that_names_what_it_does_not_give_is_refused` |
| A command reads as an observer, and outside a session sends no call that changes a hold | `flui-cli`'s `a_command_reads_as_an_observer_and_acts_as_the_driver`; `a_command_that_would_change_a_hold_is_refused_outside_a_drive_session`, over the table, `flui drive call` included; `a_drive_session_keeps_a_hold_between_two_commands` |
| A drive session's file has one writer and remover, its lock's holder, and the session serves its clients one at a time | `a_drive_session_keeps_its_file_for_as_long_as_it_lives`: a session busy in a long wait keeps its file, the file of a killed one is read by nobody, a second start is refused while the first lives; `a_drive_session_ends_with_its_app`; `a_command_waits_for_the_session_that_is_starting`; `a_session_over_the_app_of_an_earlier_run_takes_no_call_for_a_later_one`; `a_command_waits_for_its_turn_past_the_time_an_app_may_take`; `an_interrupted_drive_session_makes_no_call_that_waited`; `a_drive_session_serves_eight_clients_with_its_token_one_request_at_a_time`, a ninth and a wrong token refused |
| No tool streams, and a recording is a file named for its run and opened before its first row | `flui-driver`'s `no_tool_subscribes_and_a_recording_is_a_linked_file`; `a_recordings_file_is_named_for_its_run_window_and_number`; `a_recordings_first_row_finds_its_file_open`; `a_recording_keeps_no_text_for_a_model_without_the_flag` |
| A front end keeps no line, a stop is answered under a flood of rows, and a sink's panic costs one line | `flui-driver`'s `a_blocked_sink_stops_the_reading_until_the_app_closes_at_its_bound`; `a_stop_is_answered_with_sixty_five_rows_unread`; `a_sink_that_panics_loses_one_line_and_reads_the_next` |
| A filter that can select nothing is refused | `flui-runtime`'s `a_filter_that_can_select_nothing_is_refused`, over every name of the vocabulary; it changes ADR-0403 §5's decision: accepting such a filter let a wait end at its timeout |
| `window.announcement_added` is emitted once for each message, and never for one said before an agent came | `flui-runtime`'s `an_announcement_reaches_a_subscription_and_a_wait`, `an_announcement_made_before_the_agent_came_is_not_told`, `an_announcement_reaches_a_subscriber_that_holds_no_window` |
| A hello names the events a filter may name | `flui-runtime`'s `one_driver_at_a_time_and_an_observer_never_changes_the_app` |
| With no flag nothing reaches the host, and a lane's row needs `os` | `flui-driver`'s `a_method_whose_authority_was_not_granted_never_reaches_the_app`, called by name and by type; `a_session_without_the_os_authority_has_no_lane`; `a_path_needs_the_files_authority`, `a_grant_that_names_what_it_does_not_give_is_refused` and `every_tool_is_described_by_its_method`, over the table; the `const` assertion in the table's macro |
| A model lets the app go, and is told of no loss it asked for | `flui-driver`'s `a_model_lets_the_app_go`, `a_loss_before_a_close_is_not_told_after_it`, `a_loss_a_cancelled_call_found_is_not_told_by_the_close` and `a_close_nobody_waits_for_does_not_hold_up_the_calls_after_it` |
| The core set | `flui-protocol`'s `the_core_set_is_the_thirteen_tools_mcp_lists_by_default`, which exists, with `window.log` for `app.launch`: the old list let a model start a process by default |
| Every tool writes four hints from its row | `flui-driver`'s `every_tool_is_described_by_its_method` and `the_hints_say_what_a_call_leaves` |
| The list is one for every connection, in table order, within its budget | `Grant::listed`, a function of the grant and the table alone; `with_no_flag_the_core_methods_are_the_tools`, which holds the size of the core descriptions and parameters; the spec's token-size test of a snapshot's outline |
| Both eras are served | `flui-driver`'s `a_handshake_chooses_a_revision` and `a_request_may_name_its_revision_itself`, which also gets the supported revisions for one it does not serve |
| The break is published (§11, question 10) | `flui-protocol`'s `the_wire_schema_is_the_one_its_version_published`, which exists, over the golden schema of each version that brings a section of this record, and each version's `BREAKING` entry |

## Pros and cons of the options

### 1. The connection owns what it started; the window keeps the rest

- Good, because it is the code as it stands.
- Bad, because a driver that goes with the clock at zero leaves the app frozen, and a build
  chip outlives the `flui run` that reported it.
- Bad, because a redial drops a recording and a subscription with no sign, and their numbers
  name others on the next connection.
- Bad, because the release is ordered by a count taken before the drain, which places an
  earlier driver's release after a later driver's call.

### 2. A lease that restores, with a ledger in the adapter

- Good, because everything a client set ends with it.
- Bad, because the same fact has three records (the lease's, the holder the state names, the
  adapter's ledger), and orders of events exist in which two disagree: a release against a
  call queued behind it, two holders whose lives overlap.
- Bad, because a restore writes a saved value over whatever the next holder set.
- Bad, because the ledger lists what the adapter sent, not what the app holds: a release row
  it did not list, a call that timed out and a hold the app ended by itself each leave it
  wrong.

### 3. The window's runtime owns every hold, and the lease ends in band

- Good, because the order of a release is the inbox's, and the borrow checker places a
  lease's end after its calls.
- Good, because a hold is a value the window reads while its lease lives, so there is nothing
  to restore and no later holder to overwrite.
- Good, because what is held is asked of the one place that holds it.
- Bad, because the inbox's admission changes for every producer.

### 4. The front end's process owns the state

Playwright MCP keeps the browser context in the server, relaunches it after an idle timeout
and loses its state by design (`README.md`, `--isolated`, `--idle-timeout`, read at `main`).

- Good, because the app needs no record of clients.
- Bad, because a front end that is killed undoes nothing: the browser it owns dies with it,
  and a FLUI app does not.
- Bad, because every front end repeats the undo, and the CLI has no process to keep it in.

### 5. A hold under a named handle with a time to live

MCP's guidance for a stateful tool is an explicit handle with a stated lifetime
(`server/tools`, "Stateful Tools").

- Good, because a hold survives a redial.
- Bad, because the deadline has no conversation to serve it, and a driver that connects
  inside it inherits a paused clock and pressed keys it did not ask for.
- Bad, because the handle is a bearer of the seat: whoever presents it drives.

### 6. No hold: each call is a whole flow

- Good, because nothing can outlive a call.
- Bad, because a model reads the screen between steps, and a span or a recording across
  several acts has no call to live in.

### 7. The effect alone

- Good, because the table has no new column.
- Bad, because `recording.start` reads `read_only`, is hinted read-only and is retried into a
  second recording.

### 8. Takes and releases, a reach, and two predicates

- Good, because it names what a row leaves.
- Bad, because `clock.set` takes, releases or neither by its parameters, so the column is wrong
  for two of three calls, and a gesture that only plays input has no value.
- Bad, because the two predicates were written beside the column and could disagree with it.

### 9. `leaves`, tied to the parameters, the handler's reach and a table test, and `needs`

- Good, because the row's bound, the call's fact and the handler's reach are one declaration
  the compiler checks, and the table test checks what each handler leaves against it.
- Good, because the hints, the retry rule and the CLI's refusal are functions of it.
- Bad, because each holding row writes a function of its parameters.

### 10. A row for each behaviour

- Good, because every row has one behaviour and a static hint is exact.
- Bad, because `input.inject` cannot be split: what it leaves is in its sequence.
- Bad, because it respells rows ADR-0403 just named, and adds three tools for one clock.

### 11. Hints written by hand

The Dart and Flutter MCP server marks its `flutter_driver` tool `readOnlyHint: true`, and the
tool taps and enters text (`pkgs/dart_mcp_server/lib/src/mixins/dtd.dart`, `flutterDriverTool`,
read at `main`).

- Good, because each can be judged on its own.
- Bad, because nothing holds a hint to what the tool does.

### 12. A command sends every row

- Good, because the CLI has no rule.
- Bad, because `flui drive perf start` succeeds and measures nothing, and a press left down
  is cancelled as the command exits.

### 13. Refuse held input, and keep the connection for a time

- Good, because the worst case, a stuck key, cannot happen.
- Bad, because it covers input alone, and a `--for` time is a hold with a deadline (option 5).

### 14. Refuse what changes a hold, and a session process

WebDriver has the same shape: a driver process holds the session, and each client command
names it.

- Good, because one function of the row and the parameters decides, before anything is sent.
- Good, because a hold has a process that keeps its lease, and the app's rule does not change.
- Bad, because a second process runs while holds are wanted.

### 15. `subscriptions/listen` over resources

- Good, because it is the revision's own stream.
- Bad, because the filter carries no app event, the handshake revisions do not have it, and
  the client must open it again after a redial with nothing to say what it missed.

### 16. Journals and files

- Good, because a journal already has a cursor and a count of what it let go, and a file is
  bounded by the disk, not the context.
- Bad, because a model polls.

### 17. The Tasks extension

- Good, because a task survives a disconnect.
- Bad, because a task id is state of the adapter with a lifetime of its own, and the
  extension is refused to a client that did not declare it.

### 18. Tiers alone

- Good, because one switch decides what is listed.
- Bad, because a tier is a context budget: `--caps input` for one gesture would also grant OS
  input.

### 19. Host-reaching rows in tiers of their own

- Good, because the list shows the boundary.
- Bad, because the `os` path is a parameter of core rows, which no tier separates, and a new
  tier is a value added to a closed union.

### 20. A grant, checked at the driver's seam

- Good, because the lane, the launcher and the dialer are where the host is reached, so every
  row and every parameter that gets there is checked once.
- Bad, because the person states the grant when they configure the server, not when it is
  used.

### 21. A confirmation at each call

- Good, because the person sees each use.
- Bad, because `input_required` exists only in 2026-07-28, and a client decides whether a
  person or the model answers it.

### 22. 2026-07-28 alone

- Good, because one era is implemented.
- Bad, because a client that opens with `initialize` has no way forward and fails
  (`basic/versioning`, the compatibility matrix).

### 23. The handshake revisions alone

- Good, because it is what clients in use speak.
- Bad, because a modern client that probes with `server/discover` reads the server as legacy,
  and R29's revision is not served.

### 24. Both eras

- Good, because every client in the matrix works, and the adapter's tools do not differ.
- Bad, because two openings are tested.

## More information

**Flutter 3.50.2.** `flutter_driver` connects to the VM service and `close` only closes that
connection (`packages/flutter_driver/lib/src/driver/vmservice_driver.dart`): semantics a
command enabled, frame synchronisation a driver switched off and died before restoring
(`runUnsynchronized` restores it in a `finally` of the driver's own process, `driver.dart`) and
a timeline it started stay in the app, with no owner to release them. A command that is slow
is warned about after five seconds (`kUnusuallyLongTimeout`) and waited for without a limit,
there is no rule for sending one again, and any number of drivers may attach, each numbered by
its own process. `integration_test` runs the test inside the app
(`IntegrationTestWidgetsFlutterBinding`, `packages/integration_test/lib/integration_test.dart`),
so it has no connection to lose and nothing a command line or a model can call step by step.
The Dart and Flutter MCP server keeps its connections in the server process, answers a dead one
`Service connection disposed.`, and marks its driver tool read-only while it taps. FLUI's
answer is the lease: the app releases what a client left when the client goes, a row states
what it leaves, and the hints are computed from it.

- MCP 2026-07-28: `server/tools` (the tool set, deterministic order, "Stateful Tools", `isError`,
  structured content, resource links); `basic/versioning` (per-request version, error -32022,
  the eras); `basic/transports/stdio` ("Backward Compatibility"); `basic/patterns/subscriptions`;
  `basic/utilities/cancellation` (`notifications/cancelled`); `schema` (`ToolAnnotations` and
  its defaults).
- `rmcp` 3.12.1, which the adapter does not use (it is async over tokio, and the adapter is blocking
  code on a few threads): `ServerHandler` has `initialize`, `discover`,
  `list_tools` and `call_tool`;
  its README states 2026-07-28 with compatibility to 2025-11-25 and earlier.
- The Dart and Flutter MCP server's `README.md`: `launch_app` is off by default, and tools are
  enabled by name or category.
- Long calls in the clients and servers of 2026-12: Claude Code moves a call of its main conversation
  to the background after two minutes and goes on calling, and ends one with neither answer nor
  progress after 30 minutes over stdio (code.claude.com, "MCP"); Cursor's editor counts the time a
  call may be silent anew at each progress notification, and its command line ends one after 60 s
  whatever it hears (forum.cursor.com, topic 160548); Chrome DevTools MCP queues calls for each page,
  so those on two pages overlap.
- Revisit §8 when a client in use reads `subscriptions/listen` and an app event has a resource
  form; §10's "Not used" when a call outlasts what clients wait for a tool even with `cancel`;
  §5's width if a front end ever serves several runs at once.
