# ADR-0419: A window's runtime owns every hold a development client leaves, under the client's lease, and a front end keeps no record of it

- **Status:** Proposed (2026-12-08)
- **Date:** 2026-12-08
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
| `flui mcp` dials again inside a call and tells its caller nothing: a broken connection is replaced, and a call that does not change the app is sent again | `crates/flui-cli/src/agent/mcp.rs:482`, `:541` |
| The CLI's client queues incoming lines without a bound, and `flui mcp` reads them only while a request waits | `crates/flui-cli/src/agent/client.rs:111`, `:170` |
| A recording's and a subscription's number is counted from 1 on each connection, so a number names another recording on the next | `crates/flui-protocol/src/record.rs:88`; `events.rs:89` |
| A window's handle is its presentation's number and an element's is its node's generational id: both start again in the process that replaces the app | `ui_runtime/agent.rs:424`; `crates/flui-protocol/src/tree.rs:131` |
| `recording.start`, `perf.start` and `events.subscribe` are `read_only` rows that leave state: a start that timed out is answered retry `soon`, and the retry starts a second | `crates/flui-protocol/src/method.rs:77`, `:514`, `:547`, `:553` |
| The shipped server speaks the handshake revisions only, declares tools only, and writes one or two of the four hints | `mcp.rs:52`, `:146`, `:166`, `:212` |
| `app.launch` is a core row and takes any executable with arguments | `method.rs:585`; `crates/flui-protocol/src/session.rs:283` |
| Four shipped tools hold state as observers: `flui record` a recording, `flui perf record` a span, `flui run` the build status and a subscription to its reloads | `crates/flui-cli/src/commands/record.rs:62`; `commands/perf/record.rs:65`; `agent/build_report.rs:71`; `agent/reload_outcome.rs:173` |
| MCP 2026-07-28 has no session: the tool set "MUST NOT vary per-connection", a server "cannot rely on implicit per-connection state", and an omitted hint reads as destructive and open-world | `server/tools`, "Capabilities" and "Stateful Tools"; `schema`, `ToolAnnotations` |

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
| Places of the owner's inbox a lease reserves | 1 while its window is open, 0 once it has closed | `an_open_lease_reserves_one_place_of_the_inbox`; `a_lease_on_a_closed_window_frees_its_place` |
| Lines a front end keeps between its socket and its sink | 0: each line that answers no request goes to the sink as it is read | `a_stop_is_answered_with_sixty_five_rows_unread` |
| A recording's or a subscription's number | below 2^32, so exact in a JSON reader that holds a double | `a_hold_number_is_minted_below_two_to_the_thirty_two` |
| What a qualified reference adds to a handle | 8 characters | `a_qualified_handle_is_eight_characters_longer` |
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
    }
}
```

A **lease** is one client's standing in one window. The window's runtime keeps the table of
its leases on the owner thread, and the table is the one record of who holds what:

```rust
// flui_view::dev_agent
/// One client's standing in one window. `Send`, not `Clone`: one holder, one end.
pub struct WindowLease { /* the window, the lease's id, the place its end is sent with */ }

impl AgentWindow {
    /// Ask the window for a lease. The owner admits it by delivering it (§2).
    pub fn lease(&self, role: ClientRole) -> Result<AgentAnswer<WindowLease>, ErrorObject>;
}
impl WindowLease {
    pub fn call<M: WindowMethod>(&self, params: M::Params)
        -> Result<AgentAnswer<M::Output>, ErrorObject>;
    /// A subscription to this window's events (the filters name it or no window).
    pub fn subscribe(&self, filters: Vec<EventFilter>)
        -> Result<AgentAnswer<AgentEvents>, ErrorObject>;
    pub fn record(&self, params: RecordParams)
        -> Result<AgentAnswer<AgentRecording>, ErrorObject>;
    /// End the lease now (§2). A wake of the owner that unwinds is returned; the end is
    /// already in the inbox.
    pub fn end(self) -> Result<(), CaughtPanic>;
}

// flui_runtime::ui_runtime::agent_lease, owner thread only
pub(crate) struct Leases {
    driver: Option<DriverLease>,
    observers: Vec<ObserverLease>,
    /// The one lease whose build status the window draws, and that status.
    overlay: Option<(LeaseId, BuildStatus)>,
}

/// What a lease that only observes can hold.
struct ObserverHolds {
    span: Option<PerfSpan>,
    recordings: Vec<RecordingTap>,
    subscriptions: Vec<Subscriber>,
}
/// What the window's one driver lease can hold.
struct DriverHolds {
    observed: ObserverHolds,
    input: HeldInput,
    clock: Option<PlaybackRate>,
}
```

- **One door.** `AgentWindow::lease` is the only way to ask a window anything.
  `AgentWindow::call`, `subscribe`, `record` and `input_lease`, `InputLease`, the port's list of
  released leases and its count before the drain, the dispatcher's `LEASED` list of method
  names, its `Subscribed::asked` and `reached`, and the sweep that finds a recording whose reader
  went are deleted in the change that builds this section. A conversation holds one lease for
  each window it has called, opened with its hello's role on first use; an in-process
  connection (ADR-0400) holds one the same way.
- **An observer cannot hold input or a clock rate.** The type has no field for either. The
  method table states the same from the other side: a row whose hold is `Input` or `Clock` has
  an effect that changes the app, by a `const` assertion in the table's macro, and
  `ClientRole::may_call` already refuses an observer such a row (ADR-0395 §1).
- **The window reads a hold; nothing is restored.** The clock runs at the driver lease's rate
  while that lease holds one and at the presentation's own rate otherwise. Only the agent sets
  the rate (`presentation/motion.rs:120`, in `apply_motion`, is the one caller of `set_rate`
  outside tests and documentation examples), so the rate with no hold is a constant of the
  presentation, not a saved copy. At most one lease of a window holds the overlay: a report
  takes it from whichever lease held it, so the window draws the latest report, and when that
  lease ends no older report comes back. A lease that ends takes its values out of the table,
  and the next read finds what is left.
- **Bounds.** A window admits one driver lease and at most 7 observers' leases, and a runtime
  at most 32 observers' leases; one more observer is refused `busy`, retry `soon`, and a window's
  driver always finds its place. A lease holds one span, 4 recordings and 16 subscriptions; a
  window keeps 64 subscriptions and 8 spans, and a runtime 8 recordings, of which observers'
  leases hold at most 6, so a driver's `recording.start` finds a place. The runtime counts them
  from the lease tables when it admits one, since the lease states its role: no counter is kept
  beside them. `Limits::recordings` leaves the service.
- **A subscription is one hold of one lease.** Its filters name the lease's window, and a filter
  that names no window is resolved once, as the subscription is made, to the app's only window,
  as a locator that names none is (`agent/dispatch.rs:415`, `only_window`); a filter that names
  another window is `invalid_argument`. A window at its bound refuses the subscription to its
  caller, `busy`, retry `soon`: nothing asks again in the background. A client that follows a
  window opened later reads `window.list` and subscribes there. A subscription to an event that
  is no window's (`app.reloaded`) reads the service's bounded log through a cursor
  (`agent/process_events.rs`): it holds nothing in a window, is the conversation's, goes with
  it and counts against `Limits::subscriptions` (16), which stays. A subscription selects the
  app's events or one window's, never both: a mix is `invalid_argument`.
- **What else ends a hold.** The row that releases it (`input.release_actions`, `perf.stop`,
  `recording.stop`, `events.unsubscribe`, `clock.set` to the presentation's own rate); the
  window's close, which ends every lease in it (§2); and the runtime's drop. A recording that
  ended by itself is kept by its lease, with what it came to, until `recording.stop` names it
  or the lease ends.

### §2. A lease opens and ends by a command of the owner's inbox

```rust
// flui_runtime::ui_runtime::commands
/// One place of the owner's inbox, taken before its command exists. Not `Clone`. The owner
/// frees the place when it takes the command, and a permit dropped unsent frees its own.
pub(crate) struct InboxPermit { /* the inbox's count of free places */ }

/// The place a lease keeps for its end. Two may spend it, the lease's drop and the window's
/// close; one atomic says which did. The first `take` gets the permit, every later one `None`,
/// and a place nobody took is freed when the last holder of it drops.
pub(crate) struct EndPlace { spent: AtomicBool, inbox: Arc<InboxPlaces> }
impl EndPlace { pub(crate) fn take(&self) -> Option<InboxPermit>; }

impl UiCommandSender {
    /// `ChannelFull` when every place is taken.
    pub(super) fn reserve(&self) -> Result<InboxPermit, CommandSendError>;
    /// Cannot be refused for room. `OwnerGone` when the runtime has dropped.
    pub(super) fn send_reserved(&self, place: InboxPermit, command: UiCommand)
        -> Result<(), CommandSendError>;
}

pub enum UiCommand {
    // …
    /// Admit a lease on the addressed presentation and deliver it.
    AgentLeaseOpen { presentation_id: PresentationId, role: ClientRole,
                     end: InboxPermit, reply: Reply<WindowLease> },
    /// End a lease: release everything it holds, in this owner turn.
    AgentLeaseEnd { presentation_id: PresentationId, lease: LeaseId },
}

// flui_view::__runtime
impl<T> Reply<T> {
    /// Send the answer, or give it back when nobody takes it.
    pub fn deliver(&self, answer: Result<T, ErrorObject>) -> Result<(), Result<T, ErrorObject>>;
}
/// The owner's, for a lease it could not deliver: frees its end place and sends no end.
pub fn withdraw_lease(lease: WindowLease);
```

Every command enters the inbox with a permit: `send` is `reserve` then `send_reserved`, and the
channel has the capacity the permits count, so a command sent with a permit always has room.

- **Open.** `AgentWindow::lease` reserves two places, one for the open and one the lease keeps
  for its end, and is refused `busy`, retry `soon`, when it cannot. The owner mints the lease's
  id from an `IdMint` of the window, never reused, puts the lease in the table with its
  `EndPlace` and sends the `WindowLease` with `Reply::deliver`, which carries the place as a
  value of the port's that `flui-view` does not open (`AgentPort` is the seam, and the permit's
  type stays in `flui-runtime`). The owner admits a lease only by delivering it: when the asker
  has gone, `deliver` gives the lease back, and the owner withdraws it in the same turn, taking
  it out of the table and freeing its place, with no end queued. A lease delivered into an
  answer its asker drops unread ends from the asker's thread as any drop does, before that
  asker's conversation frees its seat.
  The window has one driver's seat: an open as `driver` while a driver lease is in the table
  is refused `not_driver`, retry `soon`, and its place is freed. Whether the seat is free is
  read by the owner from the table, in the order the inbox gives, so a wire driver and a test's
  in-process connection cannot both hold it.
- **End.** `WindowLease::end` takes the end place; when it gets it, it sends `AgentLeaseEnd`
  with that place, which cannot be refused for room, and then wakes the owner under `catch`. A
  wake that unwinds leaves its ticket in the inbox's wake debt, so the next ingress delivers
  it, and is returned. When the close already took the place, `end` sends nothing. `Drop for
  WindowLease` calls `end` and raises what it returns (ADR-0281). The end follows every call the
  lease sent: a call borrows the lease and has enqueued its command when it returns, and `end`
  needs the lease no longer borrowed, so the compiler and the queue's order place the end last.
  It precedes every command sent after it, the next driver's open among them.
- **One owner turn.** The owner takes the lease out of the table first, then releases what it
  held, in the order one function states, whose body names every field of `DriverHolds`,
  `ObserverHolds` and the lease's share of `Leases::overlay` with no `..`, so a kind added later
  does not build until its release is written: contacts cancelled and keys lifted, the latest
  first, and the gesture under way taken back; the queued injections and held acts answered
  `gone`; the clock's rate; the span; each recording's tap, with no `end` row, since its reader
  went with the holder; each subscription; the build status when this lease held it. The table
  is committed before any of it runs (ADR-0287). Each item is released under one `FirstPanic`,
  contact by contact, key by key, tap by tap, so a handler of the app that panics on one
  cancelled contact keeps neither the next contact nor any other kind held, and the first
  panic continues after the last release. A request of the lease still parked (a wait, a read
  parked for the next scene) is answered `gone`; its asker went with the holder, so the send
  finds nobody and costs nothing.
- **A window that closes.** The close ends every lease in it, and its readers may still be
  alive, so it answers them first: each recording ends with its `end` row, and each parked
  request and held act is answered `gone`, as the window's close answers them today
  (`ui_runtime/agent_record.rs:10`, `agent_wait.rs:63`). Then it takes the leases out, releases
  the rest as above and takes each lease's end place, so a lease on a closed window holds no
  place of the inbox and its later `end` sends nothing. An end the holder sent before the close
  took the place names a presentation that is gone when the owner takes it, and is dropped. A
  runtime that dropped answers an end `OwnerGone`: in every case, nothing is held.
- **The seam.** Every transition of the table is a method of
  `ui_runtime::agent_side::AgentSide` (ADR-0402 §1) that returns its `FirstPanic`:
  `open_lease`, `end_lease`, `end_leases_of` on a close and `end_all_leases` on the runtime's
  drop; the drain, the close and the drop reach the table through them alone. The frame reads
  two plain fields of `PresentationState` that name no item of the agent, the clock's rate
  (`Option<PlaybackRate>`) and the build status drawn (`Option<BuildStatus>`); `Leases::commit`
  writes both from the table at the end of every method that changes it, and nothing else
  writes them. A binary without an agent keeps the two fields and links no lease.
- **The seat of ADR-0288 §8 stands, restated whole.** The hello names what its client may do:
  `Hello.role`, a `ClientRole` of `driver` (the default) or `observer`. One conversation holds
  the service's driver seat at a time; a second driver's hello is refused `not_driver`, retry
  `soon`, and closed. An observer reads, subscribes and annotates beside the driver: its hello
  lists only the methods it may call, a call of its that changes the app is answered
  `not_driver`, and it never claims the exit on disconnect. When the driver's conversation
  ends it lets go of its requests, ends each of its leases with `end` under one `FirstPanic`,
  frees the seat, and then continues the first panic, so the next driver's first open queues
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
    /// Plays through the lease's hold of this kind and leaves it as it found it on every exit.
    Plays(Hold),
    /// Sets or releases the lease's one hold of this kind; a set fills it when it is empty.
    Touches(Hold),
    /// Can make a hold of this kind beside what the lease holds.
    Makes(Hold),
}

/// What one call does to the hold its row names, read from its parameters alone.
pub enum Change {
    /// Leaves the hold as it found it: a gesture, a clock's step or read.
    Passes,
    /// Sets the lease's one hold of the kind, filling it when empty. A repeat leaves the same.
    Sets,
    /// Makes a hold that was not there. A repeat is refused or makes a second.
    Makes,
    /// Lets the hold go. A repeat finds none, and what the first answered is lost to it.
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
    }
}

pub trait Method: sealed::Sealed + 'static {
    // NAME, SERVED_BY, EFFECT, TIER as they are
    type Params: Handles;
    type Output: Handles;
    const LEAVES: Leaves;
    const NEEDS: Option<Authority>;
    fn change(params: &Self::Params) -> Change;
    /// Whether this call may be sent again when its answer did not arrive (§4).
    fn repeats(params: &Self::Params) -> bool {
        !Self::EFFECT.changes_app() && matches!(Self::change(params), Change::Passes | Change::Sets)
    }
}
```

A row of the table gains two words after its effect, `leaves nothing`, `plays <Hold>`,
`touches <Hold>` or `makes <Hold>`, and `needs <Authority>` where it needs one. The macro
writes `change` for a row that leaves nothing or plays (`Passes`); a row that touches
implements `Touching::touch`, whose return type `Touch` has `Passes`, `Sets` and `Releases`
and no `Makes`; a row that makes implements `Making::change`. A row not declared to make a
hold cannot say that a call made one.

| Row | Leaves | `change` |
|---|---|---|
| `input.inject`, `input.perform_actions` | makes `input` | `Makes` when the sequence ends with a contact down or a key pressed, else `Passes` |
| `input.release_actions` | touches `input` | `Releases` |
| the gestures that play input: `element.tap`, `double_tap`, `long_press`, `drag_to`, `fling`, `swipe`, `pinch`, `press_keys`, `type_text`, `scroll_until_visible` | plays `input` | `Passes`: a gesture that stops part of the way lets go at once of what it pressed, and what the lease held before it stays held (`ui_runtime/agent_input.rs:28`) |
| `clock.set` | touches `clock` | `Sets` with a rate, `Releases` with the presentation's own rate, `Passes` with a step or neither |
| `overlay.show_build_status` | touches `overlay` | `Sets`: a report takes the overlay from whichever lease held it, and `succeeded` sets it to none, so a repeat leaves the same |
| `perf.start`, `recording.start`, `events.subscribe` | makes `span`, `recording`, `subscription` | `Makes` |
| `perf.stop`, `recording.stop`, `events.unsubscribe` | touches the same | `Releases` |
| every other row | nothing | `Passes` |
| `app.launch` | nothing, needs `launch` | |
| `session.attach` | nothing, needs `attach` | |
| each row a lane serves | needs `os`, by a `const` assertion | |

`clock.set` stays one row (ADR-0403 §1): the column is the row's bound and `change` is the
call's fact, so a read of the clock is not treated as a hold.

The runtime's dispatch of an `Agent` row is generated from the same words, as ADR-0395 §1 did
for an annotating row. A row that leaves nothing is served through `Serve`, whose context
reaches no lease. A row that plays, touches or makes `K` is served through a trait whose
handler is handed the caller's hold of kind `K` and no other, so a method declared to leave
nothing that would keep state does not build, and neither does one that would keep it outside
its lease. The compiler holds the declaration, `change`'s type and the handler's reach. That a
handler leaves what its `change` says is a table test (Confirmation): a `Driver` row such as
`input.perform_actions` composes the agent's rows in `flui-driver` and has no handler the
runtime generates.

### §4. One rule for a call that is sent again

`Method::repeats` is the rule, and four places read it: the server's timeout answer,
`flui-driver`'s connection, a front end's redial over a broken connection, and the test
generator of a trace.

- A call with no answer within its budget (`reply_timeout` plus what the window may hold it
  for) is answered `timeout`: retry `soon` when it repeats, and `may_have_run` with retry
  `never` when it does not. A call that changes the app may have run. A call that makes a hold
  may have made it, and one that releases may have let it go: `session.holds` (§6) says which,
  on the same connection.
- A call that timed out stays queued and runs, but for three: a wait and a held act whose asker
  went are let go, and so is a call whose change is `Releases`. The owner skips such a call
  when its asker has gone (`ReplySender::is_awaited`), so a stop past its deadline leaves its
  span or recording, and the report it would have answered, for the next stop.
- A call whose connection broke before its answer is sent again on a new connection only when
  it repeats. The lease it was asked through has ended, so what it made is gone; the caller is
  told the connection was replaced (§7) and asks again itself.
- A request can be withdrawn. A client line `{"cancel": <id>}`
  (`flui_protocol::envelope::Cancel { cancel: RequestId }`) names one of the conversation's
  requests; the conversation reads it ahead of its queue, answers the request `timeout` at once
  by the first bullet's rule and lets its answer go, so the owner treats it as it treats any
  request whose asker went. A request already answered, or an id the conversation does not
  hold, is not answered again. `flui mcp` sends it for MCP's `notifications/cancelled`, and
  `flui drive` for Ctrl-C.
- Against today's rule (`!changes_app()`) six rows change: `perf.start`, `recording.start` and
  `events.subscribe` stop being retried, and so do `perf.stop`, `recording.stop` and
  `events.unsubscribe`. A build status, which sets, is still sent again.

This restates the rule of three records whole.

*ADR-0288 §4, order and bounds.* Requests run in order, one at a time, so an act followed by a
read reads the act's effect. A conversation holds at most `Limits::queue` requests, waiting,
running and answered but not yet transmitted; one more is answered `busy`. A `cancel` line is
read ahead of the queue. A request answers `timeout` at `reply_timeout` plus what the window
may hold it for, by the rule above. Events are taken between answers, in turn from each
stream, while fewer than 64 lines wait to be transmitted; a stream not read keeps its events
and counts the ones it has no room for. More than 1024 lines waiting means the client is not
reading, and the conversation closes. A window that has no room for a subscription refuses it
to its caller.

*ADR-0395 §4, a call that timed out.* The paragraphs above replace it: the predicate is
`repeats`, where it was `changes_app`.

*ADR-0238 §5, input paths.* Every action names `semantic`, `synthetic` or `os`. A session has a
preferred path, `synthetic` by default on every target. Each result names the path used and
its `effect`, and `require` refuses a fallback. OS input is opt-in and never takes a
developer's desktop unasked: it is announced before the first event (devices and estimated
duration); any input the lane did not inject aborts the run, releases everything and ends it
`cannot_verify` (`interrupted_by_user`); a lane that cannot tell the user's input from its own
refuses OS input on a shared desktop; the session and report name an isolation mode (Windows
Sandbox or a second session, Xvfb or a separate seat, an emulator, the Simulator, headless
Chrome) or `shared`. For `os` input, `ran` means the app's input journal observed the event;
otherwise the effect is `may_have_run`. No call is sent again unless it repeats. Input is a
typed per-device action sequence in BiDi `input.performActions` form (pointer: mouse, touch or
pen; wheel; keys; text; IME; trackpad). A gesture is the agent's row on the synthetic and
semantic paths, held by the window until its target is actionable (ADR-0400 §2); on the `os`
path the driver composes it from the agent's methods and its lane. A front end reaches the
`os` path only through a lane, and has one only with the `os` authority (§9).

### §5. A reference names the run of the app that minted it

```rust
// flui_protocol::session
/// One run of an app's agent service. Compared for equality only.
pub struct Epoch(NonZeroU32);

pub struct HelloReply { /* … */ pub epoch: Epoch }

/// A handle as a front end shows it to a caller that outlives its connection:
/// `k7f2m9a/w1/e12`, seven characters of lower-case Crockford base 32 and a `/`.
pub struct Qualified<H> { pub epoch: Epoch, pub handle: H }

// flui_protocol::method
/// Where a wire type holds a handle, as a walk over its JSON form. Derived for every type a
/// row's parameters or output reach, and required of both by the table's macro, so a type
/// that gains a handle field gains its place in the walk.
pub trait Handles {
    fn each_handle(json: &mut Value, visit: &mut dyn FnMut(HandleKind, &mut String));
}

// flui_runtime::agent
pub struct ServiceConfig { /* … */ pub epoch: Epoch }
```

- Each host fills `ServiceConfig::epoch` from its target's random source when it builds the
  service, once for the service's life: the operating system's (`getrandom`) on a native
  target, a headless host's included, and the page's `crypto.getRandomValues` on wasm32. Every
  hello reply names it. A request line may carry `epoch` beside `id`, `method` and `params`. A
  request whose epoch is not the service's is answered `stale`, retry `never`, with a handle of
  kind `process`, before its parameters are read: no handle and no journal cursor in it is
  looked up.
- `flui drive` and `flui mcp` print every handle qualified (a window, an element, a recording,
  a subscription) and accept none unqualified. `Handles::each_handle` is the one walk that does
  both: over a call's parameters, a `--params` value included, it strips each qualifier and
  collects its epoch, and over an answer it adds the connection's. A call whose handles name
  two epochs is refused `invalid_argument` by the front end. A journal is read through its
  window's handle, so a cursor is checked with it. Inside a snapshot a node keeps its bare
  `e12`; the tree's `window` carries the epoch.
- `flui mcp` sends its connection's epoch on every request, whether or not it names a handle,
  and keeps the last epoch a hello named. A redial whose hello names another answers the call
  in hand `stale`, retry `never`, without sending it, and says that the app was replaced (§7);
  the next call goes to the new run. A `flui drive` command outside a drive session sends the
  epoch its call's handles name, and none when they name none.
- A handle of the same run stays the app's (ADR-0238 §4): an element or a window named by one
  connection is valid on the next and for another client, which is what lets one command use
  the handle another printed. A lease is not part of a window's or an element's handle.
- The service mints a recording's and a subscription's number, one mint for each kind and the
  service's life (`AtomicIdMint`, since conversations run on several threads), below 2^32; past
  it the mint answers `IdExhausted` and the start is refused `busy`, retry `never`. A number
  names one hold in that run and is found only in the conversation whose lease holds it: from
  any other it is `unknown_handle`, as it is today for a recording.
- `flui_driver::Device` does not dial again: a connection is one conversation with one run,
  so the handles a Rust test holds cannot outlive their epoch, and its requests carry none.
- A match of two epochs by chance has probability 2^-32 for each replaced run, and then only a
  handle whose number also names something live is taken.

### §6. `session.holds`

```rust
/// What the caller's leases hold, window by window.
SessionHolds = "session.holds", Agent, ReadOnly, leaves nothing, Control,
    $crate::session::Empty => $crate::session::Holds;

pub struct Holds {
    pub windows: Vec<WindowHolds>,
    /// Subscriptions to the app's events, no window's (§1).
    pub app_subscriptions: Vec<u64>,
}
pub struct WindowHolds {
    pub window: WindowId,
    pub contacts: u32, pub keys: u32, pub gesture: bool,
    pub clock_rate: Option<f64>,
    pub span: bool, pub recordings: Vec<u64>, pub subscriptions: Vec<u64>,
    /// This lease holds the build status the window draws.
    pub build_status: bool,
}
```

The conversation asks each window it has a lease on, through the lease, so the answer follows
every call sent before it. `WindowHolds` is built from the lease's record with every field
named. It is the instrument for four claims: what a call that timed out made or released (§4),
what a test left at its end (ADR-0400 §7), what a command or a model holds now, and what a row
leaves (Confirmation). A front end answers the question by calling it and keeps no list of its
own.

### §7. A front end whose caller outlives its connection

**`flui mcp`.** The adapter holds one connection to the app, opened on the first call, and
one to the run endpoint (ADR-0401 §4). It connects as `observer` under `--read-only` and as
`driver` otherwise, for the life of the process: a role is not changed on a connection. Its
state is the two sockets, the output directory, the last epoch and one flag.

- A call on a broken connection dials again within its connect wait. A driver hello refused
  `not_driver`, retry `soon`, is dialed again until that wait ends, since the seat may still be
  held by the adapter's own earlier conversation, which a relay ends a little after the socket.
  The call is sent again when it repeats (§4); otherwise its failure is returned.
- The first result returned on a connection that replaced an earlier one opens with a text
  block and carries `_meta["dev.flui/connection"] = "replaced"`: the app released everything
  the earlier connection held (the kinds of `Hold`, listed from the vocabulary), and, where
  `session_holds` is listed, that it says what this one holds. When the epoch changed too it
  says that the app was replaced and every earlier reference is refused. The text names only
  listed tools. The statement needs no record of what was held: §2 makes it true of every
  lease that ended.
- A client that restarts the server is not told. What tells it is the app: a hold's number
  from another conversation is `unknown_handle`, a reference of another run is `stale`, and
  `session_holds`, listed whenever a tool that can leave a hold is (§9), says what is held.
- `--idle-timeout <duration>` closes the app connection after that long with no call, which
  ends its leases; the next call dials again and its result says the connection was replaced.
  With none given the connection stays, since a model that paused the clock meant it to stay
  paused between its own calls, and a person who wants an idle client to let go says so.

**`flui drive`.** A command connects as an observer for a row an observer may call and as the
driver otherwise, calls once and exits; a driver refused `not_driver` exits 1 with the error.

- Outside a drive session a command sends a row that plays, touches or makes a hold only when
  `change(params)` is `Passes`. A call that would set, make or release one is not sent: the
  command exits 2 with `not_supported`, capability `drive_session`, saying that the hold would
  end with the command. `flui drive call <method> --params <json>` is held to the same
  function, since it has the row and the parameters.
- `flui drive session start` runs in the foreground, holds one driver connection, binds a
  private endpoint as the run endpoint is bound (ADR-0401 §2) and then writes `flui-drive.json`
  beside the session file: its endpoint, its token and the epoch of the app it drives. It alone
  writes that file, and `flui run` alone writes the session file. It removes its file and exits
  when its app connection ends (the app went or was replaced) and on `flui drive session stop`,
  and its leases end with it. It serves one request at a time, at most 8 clients that present
  its token, and answers the app's answers unchanged.
- A command that finds `flui-drive.json` reads the app's epoch from an observer hello, which
  holds nothing, and calls through the drive session, every row included, under the one lease
  set the session holds. A file whose endpoint does not answer, or whose epoch is not the
  app's, is what a session that died left: the command removes it and runs as outside a
  session.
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
- **A recording is a file.** The adapter is the recording's reader: its connection's sink
  appends each `recording.row` and `recording.native_line` to
  `<output-dir>/recording-<epoch>-<number>.jsonl`, a file it creates new (`create_new`) when the
  start is answered, and `recording_stop` answers the summary and a `resource_link` to the file.
  No row enters the model's context. The name is a function of the qualified handle, so two
  runs or two adapters sharing a directory never write one file, a stop answered
  `unknown_handle` after a redial still links the rows written before the connection went, and
  the adapter keeps no table of files. A file that exists already is not opened: the adapter
  stops the recording and answers the start with the error. A recording keeps no text for a
  model: the tool's schema has no `keep_text` and a call that names it is refused
  `invalid_argument`, unless the person started the server with `--keep-text`.
- **The connection's sink.** `flui mcp`, `flui record`, `flui perf record` and `flui run`'s two
  reporters read through `flui-driver`'s connection, and `crates/flui-cli/src/agent/client.rs`
  is deleted (§12). The connection takes its sink by value (`impl FnMut(Line) + Send`)
  and runs it on the reading thread, contained, for each line that answers no request
  (an event, a recording's row); the sink never waits on the caller. An answer goes to its
  request's slot, so a caller waiting for a stop is answered however many rows arrive before
  it. A sink that panics loses the line it held, counted, and the next line reaches it again.
  The adapter's sink is the file append above; `flui record`'s writes the row to its output; a
  `Device` built with none keeps `Events`, the ring of 1024 that drops the oldest and counts
  it. The front end keeps no line of its own: the bound is the sink's and the app's, which
  closes a conversation with more than 1024 lines unsent (§4).
- **A filter is refused when it can select nothing.** `events.subscribe` with a filter for an
  event sent unasked (`events.gap`, `recording.row`, `recording.native_line`) is
  `invalid_argument`, and for an event this build emits nowhere (`window.opened`,
  `window.announcement_added`) `not_supported`, naming the event as the capability. The
  vocabulary states which is sent unasked, and the runtime's list of what it emits is the one
  a hello's capabilities name.

### §9. What a model may cause is what the person granted at start

```rust
// flui_driver::mcp
pub struct Grant {
    pub tiers: Vec<Tier>,           // --caps; `core` is always in
    pub only: Vec<String>,          // --tools
    pub except: Vec<String>,        // --exclude-tools
    pub authorities: Vec<Authority>,// --allow os,launch,attach
    pub keep_text: bool,            // --keep-text
    pub read_only: bool,            // --read-only
    pub idle_timeout: Option<Duration>, // --idle-timeout
}
```

- A tool is listed when its tier is granted, the role may call its row, and its row needs no
  authority or one that is granted. `session.holds` is listed besides whenever a listed row
  touches or makes a hold, whatever tier is granted, so a tool that can leave a hold comes with
  the one that says what is held. The list is a function of the grant and the table, the same
  on every connection and for the life of the process, in table order.
- The check is where the host is reached, not in the list. `flui_driver::Device` is built with
  the authorities it was granted: it has a lane only with `os`, starts a process only with
  `launch`, and dials an endpoint other than its session's only with `attach`. A row whose
  `NEEDS` is not granted is refused `not_supported`, capability `authority.<name>`, whichever
  front end asked. The `os` path of a gesture is a parameter of a core row: with no lane it is
  refused `not_supported`, capability `os_input`, at the lane's seam for every row that plays
  input, and the listed schema of `via` leaves `os` out.
- With no flag the server lists the core set, connects to the session it was started for, and
  reaches nothing but that app. `app.launch` moves from the core tier to `control` and needs
  `launch`; `window.log` takes its place, so the read the shipped server already lists stays
  listed. The core set is `audit.screen`, `element.locate`, `element.perform_action`,
  `element.press_keys`, `element.scroll_into_view`, `element.tap`, `element.type_text`,
  `session.close`, `wait.until`, `window.list`, `window.log`, `window.screenshot` and
  `window.snapshot`. Its gestures play input and none touches or makes a hold, so it lists no
  `session_holds`.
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
  parameters' schema and an output schema that is the row's output or the error object.
- **Hints.** All four are written on every tool, each from the row:

  | Hint | True when |
  |---|---|
  | `readOnlyHint` | the effect is `read_only` and the row leaves nothing |
  | `destructiveHint` | the effect is `destructive` |
  | `idempotentHint` | the effect does not change the app and the row leaves nothing or plays a hold |
  | `openWorldHint` | the row needs an authority or is the supervisor's, or the server has a lane and the row's hold is `input` |

- **Results.** A method's output is the result's `structuredContent` and its serialized form a
  text block; a screenshot adds image content; a recording's rows are a `resource_link` (§8).
  A method's error is a result with `isError: true` and the error object. An unknown or
  unlisted tool and a malformed request are JSON-RPC errors.
- **Cancellation.** `notifications/cancelled` names a request the adapter has sent, and the
  adapter sends `cancel` for it (§4).
- **Revisions.** The adapter serves both eras on stdio (`basic/versioning`, "Backward
  Compatibility"). A request that carries the per-request `_meta` is served under 2026-07-28,
  and `server/discover` is answered. An `initialize` request selects a handshake revision
  (2025-11-25, 2025-06-18, 2025-03-26, 2024-11-05) for the life of the process. A version the
  adapter does not serve is answered `UnsupportedProtocolVersionError` (-32022) with the
  supported ones. The tools, their hints and their results are the same in both eras, and the
  adapter's state in neither is an MCP session.
- **Not used.** The Tasks extension, `input_required` and `subscriptions/listen`: no tool
  outlives its request, and each would be state of the adapter that a redial has to account
  for.

### §11. The questions the driver spec's CLI and MCP task asks

| # | Question | Answer |
|---|---|---|
| 1 | Who owns what a call leaves; what orders a release against a queued call and two holders | The window's runtime, under the caller's lease (§1). The end is a command behind the lease's own calls and ahead of the next driver's open; an open is admitted only when delivered; a window has one driver lease, so the clock and input have one holder; the build status has one holding lease; holds are read, not restored (§1, §2) |
| 2 | What a row says; which timeouts are retried and which calls sent again | `leaves` and `needs` as columns and `change` as a function of the parameters, whose declaration and reach the compiler checks and whose effect a table test checks; `clock.set` stays one row (§3). One predicate, `repeats`, true only for a call that changes nothing and passes or sets, with ADR-0238 §5, ADR-0288 §4 and ADR-0395 §4 restated; a request can be withdrawn (§4) |
| 3 | A front end that redials | It says the connection was replaced and that everything it held was released, which §2 makes true with no record of holds; `session.holds` answers what is held now; a reference carries its epoch, a request of another run is `stale`, and a call in hand when the app was replaced is not sent (§5, §6, §7) |
| 4 | A front end that connects for each command | It sends a holding row only when the call passes; anything else needs `flui drive session`, whose file of its own names its endpoint and epoch and is removed by whoever finds it dead; a read connects as an observer and leaves the seat alone (§7) |
| 5 | Events and recordings over MCP | Journals read with `since` and a recording as a linked file named for its run and number; no `subscriptions/listen`, no resources, no prompts, so nothing is listened to across a redial or an `events.gap`; a filter that can select nothing is refused; the connection hands each line to its sink and keeps none (§8) |
| 6 | What a model may cause | `app.launch` and `session.attach` need an authority and are off with no flag, a lane's rows and the `os` path need `os`, checked at the driver's seam; `app.reload` is in `control`; a recording keeps no text without `--keep-text` (§8, §9) |
| 7 | Hints | Each from the row's effect, `leaves` and `needs`; all four always written (§10) |
| 8 | Revisions | Both eras on stdio; another version is answered with the supported ones (§10) |
| 9 | Observers' recordings, and who counts | At most 6 of a runtime's 8, counted by the runtime from its lease tables, since a lease states its role; observers hold at most 7 of a window's 8 leases (§1) |
| 10 | The schema | This record breaks the protocol. Its changes ship in the version that makes ADR-0403's respelling, under that version's one `BREAKING` entry: `HelloReply.epoch` is a required field, a request line may carry `epoch`, a client may send a `cancel` line, a subscription's filters name one window, `session.holds` is a row, `Hold` and `Authority` are new unions, `leaves` and `needs` are new fields of each method in the schema, and `app.launch`'s and `window.log`'s tiers change, which the golden schema records (`tests/wire_schema.rs` writes each method's `tier`). No value joins an existing closed union: no error code and no handle kind is added. A later kind of hold is a value added to `Hold`, weighed by ADR-0342 in the record that brings it |

### §12. What this record replaces once it is accepted

Until then it supersedes nothing. On acceptance each record below gains `Superseded-by:
ADR-0419` for what is named, and the change that builds the section in parentheses moves every
user listed with it.

**Records superseded.**

- ADR-0238 §5 whole, with the sentences ADR-0395 and ADR-0400 superseded in it, restated in §4
  here; and §9 whole (§10).
- ADR-0239 §5's first sentence, "The connection owns what it pressed" (§1, §2).
- ADR-0288 §4 and §8 whole (§4, §2). In §9: that what a sequence leaves held belongs to an
  `InputLease`, that the window takes input "through a lease only" and answers it
  `invalid_argument` through `AgentWindow::call`, that a dropped lease is recorded on the
  port and counted before the drain, and that a `Session` holds one lease for each window it
  injected into (§1, §2). In §11: that a recording's number is the connection's, that the
  connection going removes the tap, and the bound of 4 for each connection (§1, §5). How input
  plays and what a recording holds stand.
- ADR-0395 §2's sentence that the window draws the latest report, and §4 whole with the two
  resend tests its Confirmation names (§1, §4).
- ADR-0402 §1's "leases counted and released" and "the recordings swept" in the drain's list,
  which read "a lease's open and end" (§2).
- ADR-0403 §3's core set and `app.launch`'s tier; §5's row for the two events nothing emits,
  with its test `a_filter_for_an_event_nothing_emits_is_accepted_and_selects_nothing`; §7's
  last sentence (§8, §9, §10).
- ADR-0410's "A window gives out any number of leases (`AgentWindow::input_lease`)": a window
  gives one driver lease, and only it holds input (§1).

**Records that name a replaced form**, rewritten to the window lease (§1, §2): ADR-0095:45 and
`crates/flui-view/ARCHITECTURE.md:869` (`AgentWindow::call` as the one way in); ADR-0400:238,
:265, :446 ("the window's input lease"); `crates/flui-runtime/ARCHITECTURE.md:1077`,
`:1155–1156`, `:1212–1215`, `:1315`, `:1347`, `:1355`, `:1441`, `:1505–1519`;
`crates/flui-testing/ARCHITECTURE.md:187`, `:217`, `:426`, `:453`; `docs/testing.md:25`,
`:1514`; `docs/plans/specs/flui-driver/design.md:898`, `:922`, `:1058`, `:1139`;
`changelog.d/claude-project-thread-vksl9w.md:138`, whose `InputLease` is added and removed
before a release. ADR-0151:111 and :635 name `flui-platform`'s callback `InputLease`, another
type, and stay.

**Code that names a removed form** (`AgentWindow::call`, `subscribe`, `record` and
`input_lease`, `InputLease`, `LEASED`, `count_released_leases`, `release_counted_leases`,
`released_count`, `sweep_agent_recordings`, `Subscribed::asked` and `reached`), moved by §1
and §2: `flui-view`'s `src/dev_agent.rs` (with its test
`an_input_lease_carries_its_calls_and_is_released_when_dropped`) and `src/__runtime.rs`;
`flui-runtime`'s `src/agent/{dispatch,session}.rs`, `src/input_lowering.rs`,
`src/presentation.rs` and `src/ui_runtime/{agent,agent_events,agent_gesture,agent_held,
agent_input,agent_perf,agent_record,agent_serve,agent_side,commands}.rs`; `flui-testing`'s
`src/tester.rs` and `src/scenario/{headless,gesture,held_pointer,in_process,tester}.rs`;
`flui-driver`'s `src/connection/in_process.rs`; the comment at `flui-protocol`'s
`src/input.rs:257`. The tests that ask a window directly ask through a `WindowLease`:
`flui-runtime`'s `src/dev_agent/tests.rs`, `src/ui_runtime/tests/{agent_act_read,agent_audit,
agent_events,agent_inspect,agent_locate,agent_perf,agent_semantics,agent_wait,build_overlay,
frame_clock_segment_gate}.rs` and `tests/contracts/{agent_act,agent_gesture_composition,
agent_gesture_unwinding,agent_gestures,agent_input,agent_log,agent_rig,input_lowering,
settledness}.rs`, and `flui-testing`'s `tests/{scenario_frame,settledness,tester}.rs`; the
comments of `packages/flui-cupertino/tests/button.rs` and
`packages/flui-material/tests/{drawer,tab_bar_view}.rs` are rewritten, and `flui-sdk`'s
`tests/surface.rs` gains `WindowLease`.

**Tests whose expectation changes** (§4, §9). `flui-driver`'s
`a_timed_out_call_is_resent_only_when_it_leaves_the_app_as_it_was`
(`src/connection/mod.rs:204`) becomes `a_timed_out_call_is_resent_only_when_it_repeats`: it
pins `changes_app` alone, which retries a start into a second hold and a stop into a lost
report. `flui-cli`'s `a_call_whose_connection_broke_goes_again_only_when_it_leaves_the_app_as_it_was`
and `a_broken_call_goes_again_only_when_it_leaves_the_app_as_it_was` (`src/agent/mcp.rs:628`,
`:647`) go with their file, and `flui-driver`'s `a_broken_call_goes_again_only_when_it_repeats`
holds the rule in the adapter. `flui-protocol`'s
`the_core_set_is_the_thirteen_tools_mcp_lists_by_default` lists `window.log` for `app.launch`.

**`crates/flui-cli/src/agent/client.rs` is deleted** (§8), and each user moves:

| User | What replaces the client |
|---|---|
| `agent/mcp.rs`, the shipped server | deleted, with its seven `flui_*` tools (`flui_windows`, `flui_read`, `flui_locate`, `flui_act`, `flui_wait`, `flui_motion`, `flui_reload`) and `window_log`; `flui mcp` (`commands/mcp.rs`) serves `flui-driver`'s `mcp` adapter (§7–§10) |
| `agent/build_report.rs`, `agent/reload_outcome.rs` | `flui-driver`'s connection as an observer; the reload events reach `reload_outcome`'s sink |
| `agent/record.rs`, `commands/record.rs`, `commands/perf/record.rs` | `flui-driver`'s connection as an observer, whose sink writes each row to the command's output |
| `agent/listener.rs`, the tests of `agent/supervisor.rs` (`:487`) and `agent/browser/tests.rs:384` | `client::name` gives way to `flui-driver`'s `local_name` (`src/connection/socket.rs:552`), made public, so one function spells an endpoint for the side that binds it and the side that dials |
| `agent/mod.rs:15`, `:27` | the module's doc and declaration |

The shipped server's documents are rewritten for the adapter's tools:
`crates/flui-cli/README.md:290–305`, the `flui-drive` skill a new project gets
(`crates/flui-cli/src/templates/skills/flui-drive/SKILL.md`), the `flui mcp` section of
`crates/flui-cli/ARCHITECTURE.md:485`, `docs/gaps.md:697–698`, whose entry closes, and TP18 of
`docs/plans/specs/testing-platform/tasks.md`.

**The driver spec** (`docs/plans/specs/flui-driver/`):

- R28's "None can do what the others cannot" reads: "Each can do what the others can, but
  where its medium cannot keep a hold: MCP lists no tool for a row whose `leaves` names
  `subscription`, and `flui drive` outside a drive session refuses a call that would set, make
  or release a hold (ADR-0419 §7, §8)."
- R28a's core set reads "13 tools enough to read, locate, act, type, wait, take a screenshot,
  read a window's log and audit a screen; starting a process needs `--caps control` and
  `--allow launch`", and its "Every method stays reachable from MCP" reads "Every method but a
  row whose `leaves` names `subscription` stays reachable from MCP, a row that needs an
  authority once the person grants it".
- R29's refusal of an older revision goes (§10). R30's "without a daemon" holds for every call
  that leaves nothing or plays a hold, and its "handles stay valid across commands" holds while
  the app runs: a handle of a replaced app is `stale`.
- FD17's Done-when reads: the coverage tests show every method has a typed subcommand and is
  reachable as an MCP tool under some tier and grant, but the rows whose `leaves` names
  `subscription`, which the test derives from `LEAVES` over the table, not from a list of
  names; `tools/list` without `--caps` lists only the core set; an MCP stdio round trip
  launches a headless-capable example under `--allow launch`, locates, taps and asserts; `rg`
  finds no `flui_windows`, `flui_read`, `flui_locate`, `flui_act`, `flui_wait`, `flui_motion` or
  `flui_reload` outside `docs/adr/`; `crates/flui-cli/src/agent/client.rs` and `mcp.rs` are
  gone; a handle one command printed is taken by the next while the app runs and refused
  `stale` once it is replaced.

### Consequences

- Good, because a client that goes leaves nothing: a frozen clock, a stale build chip, a span,
  a tap and a pressed key end in one owner turn, whichever way the connection ended.
- Good, because no order of two clients' events needs a rule: the inbox orders them.
- Good, because a front end holds no copy of the app's state, so none can be stale.
- Good, because the dispatcher's list of leased method names, the port's released list, the
  count before the drain, the background retry of a subscription and the recording sweep are
  deleted.
- Good, because a retried start no longer makes a second recording, a stop no longer loses its
  report, and a reference from a replaced app is refused where it was taken for another node.
- Good, because a model's default list reaches one app and starts nothing.
- Bad, because every command of the inbox takes a permit, on the signal-write and
  accessibility paths too, and a lease keeps one place of 256 while its window is open.
- Bad, because a lease is asked for and answered before the first call to a window.
- Bad, because a handle a model or a shell holds is eight characters longer, and the Rust
  front end and the other two spell a handle differently.
- Bad, because a command that sets a clock rate or starts a span needs a second process, and a
  command inside a drive session pays one more hello to check its epoch.
- Bad, because a model cannot follow an event as it happens: it polls a journal or waits.
- Bad, because a subscription follows one window: a client follows a window that opens later
  by reading `window.list`.
- Bad, because a client that restarts the server learns of the loss only from the app's
  answers to its next calls.
- Bad, because `flui run`'s build status goes when `flui run` does, and comes back only with
  its next report.
- Bad, because a hold on the `os` path (a key a lane pressed through the operating system) is
  the lane's, outside the lease and `session.holds`: the lane releases it when it ends (§4),
  and the change that builds §9 adds a row to `crates/flui-native/platform-parity.toml` stating
  what each lane releases when its process is killed.
- Neutral, because one driver is still one: `flui mcp` and a `flui drive` that acts cannot
  both drive, and the second is told `not_driver`.

### Confirmation

Every test below is to be written by the change that builds its section, except where a row
names one that exists.

| Rule | Held by |
|---|---|
| A hold has one home | the compiler: `Leases`, `ObserverHolds` and `DriverHolds` are the only fields that keep a client's state, and the release names each with no `..` |
| An observer holds no input and no clock rate | the compiler (`ObserverHolds`), and `flui-protocol`'s `const` assertion that a row whose hold is `input` or `clock` changes the app |
| A lease's end releases everything in one owner turn | `flui-runtime`'s `a_lease_end_releases_every_hold_in_one_owner_turn`, a lease holding one of each kind |
| The end follows the lease's calls and precedes the next driver's | `a_lease_end_runs_after_every_call_the_lease_sent`; `a_new_driver_finds_nothing_the_last_one_held`, with the second driver's open and call enqueued before the owner's next turn |
| A lease reserves one place while its window is open and none once it has closed, and its end is admitted into a full inbox | `an_open_lease_reserves_one_place_of_the_inbox`; `a_lease_on_a_closed_window_frees_its_place`: 300 windows opened, called and closed through one conversation, and the inbox still admits a command; `a_lease_end_is_admitted_into_a_full_inbox` |
| An open whose asker went is not admitted | `an_open_whose_asker_went_is_not_admitted`, with the next driver's open already behind it in the inbox |
| One driver lease for each window, read by the owner, and observers cannot take its place | `a_second_driver_lease_is_refused_until_the_first_ends`, a wire driver against an in-process connection; `a_window_full_of_observers_still_admits_its_driver` |
| A panic in one release keeps nothing else held | `a_panic_in_a_release_still_releases_the_rest`, over two contacts and two kinds, and at two points, the first kept; `a_wake_that_panics_ends_every_lease_of_the_conversation` |
| A conversation ends its leases before it frees its seat | `a_conversation_ends_its_leases_before_it_frees_its_seat` |
| A close answers the readers it leaves | `a_close_ends_a_recording_with_its_end_row_and_answers_a_parked_wait` |
| The clock and the build status are read from the leases | `the_clock_runs_at_its_own_rate_once_its_lease_ends`; `a_report_takes_the_build_status_from_the_lease_that_held_it` |
| The lease table is reached only through `AgentSide` | the reader rule of ADR-0402; the `size` job's counter lines in `perf/size.toml`, on a full-lane run of the branch (`gh workflow run CI --ref <branch>`) |
| Recordings and leases are counted from the lease tables | `observers_hold_six_of_a_runtimes_recordings_and_a_driver_finds_a_place` |
| A subscription is one hold of one lease | `a_subscription_is_one_hold_of_one_lease`: a filter naming another window is refused, one naming none is resolved once, a window at its bound refuses the caller and is not asked again, and an app's subscription counts against `Limits::subscriptions` |
| A row declared to leave nothing keeps no state, and a hold is made only by a row declared to make | the compiler (the handler of a row that leaves nothing reaches no lease; `Touch` has no `Makes`); `flui-protocol`'s `every_row_states_what_it_leaves`, over `for_each_method!` |
| A handler leaves what its `change` says | `every_holding_row_leaves_what_its_change_says`, the `session.holds` delta of each row for each change it can return, a failure part of the way included: in `flui-runtime` for the agent's rows and in `flui-driver` for a `Driver` row |
| A call is sent again only when it repeats | `flui-protocol`'s `a_call_repeats_only_when_it_changes_nothing_and_passes_or_sets`, over the table with parameters of each change; `flui-runtime`'s `a_start_past_its_deadline_is_not_retried` and `a_stop_past_its_deadline_keeps_its_report`; `flui-driver`'s `a_timed_out_call_is_resent_only_when_it_repeats` and `a_broken_call_goes_again_only_when_it_repeats`; ADR-0395's `a_report_past_its_deadline_may_be_sent_again`, which exists and stays |
| A request can be withdrawn | `flui-runtime`'s `a_cancelled_wait_frees_the_conversation_for_the_next_request` |
| A request of another run is refused, and a call is not sent into a replaced app | `flui-runtime`'s `a_request_of_another_epoch_is_refused_before_its_parameters_are_read`; `flui-driver`'s `a_call_is_not_sent_into_an_app_that_replaced_the_one_it_was_made_for`; `flui-cli`'s `a_handle_one_command_printed_is_refused_once_the_app_is_replaced`; the compiler (`Method::Params: Handles`) |
| A hold's number is never reused in a run, and stays below 2^32 | `a_recordings_number_names_one_recording_for_the_services_life`; `a_hold_number_is_minted_below_two_to_the_thirty_two`, a mint started at its end |
| A qualified handle is eight characters longer | `flui-protocol`'s `a_qualified_handle_is_eight_characters_longer`, over every handle kind at the least and the greatest epoch |
| `session.holds` answers the lease's record | `session_holds_lists_what_each_lease_holds`, after one call of every holding row |
| A redial is said once, from no record, and names only listed tools; an idle adapter lets go when asked | `flui-driver`'s `a_replaced_connection_is_said_on_the_next_result_and_only_there`; `session_holds_is_listed_with_every_tier_that_can_leave_a_hold`, over each tier alone, the notice included; `a_redial_waits_out_its_own_earlier_conversation`; `an_idle_adapter_closes_its_app_connection_after_its_timeout` |
| A command reads as an observer, and outside a session sends no call that changes a hold | `flui-cli`'s `a_command_reads_as_an_observer_and_acts_as_the_driver`; `a_command_that_would_change_a_hold_is_refused_outside_a_drive_session`, over the table, `flui drive call` included; `a_drive_session_keeps_a_hold_between_two_commands` |
| A drive session's file has one writer and goes with its session | `a_dead_drive_session_is_removed_by_the_command_that_finds_it`; `a_drive_session_ends_with_its_app` |
| No tool streams, and a recording is a file named for its run | `flui-driver`'s `no_tool_subscribes_and_a_recording_is_a_linked_file`; `a_recordings_file_is_named_for_its_run_and_number`; `a_recording_keeps_no_text_for_a_model_without_the_flag` |
| A front end keeps no line, and a stop is answered under a flood of rows | `flui-driver`'s `a_stop_is_answered_with_sixty_five_rows_unread` |
| A filter that can select nothing is refused | `flui-runtime`'s `a_filter_for_an_event_sent_unasked_or_never_emitted_is_refused`, which replaces ADR-0403's `a_filter_for_an_event_nothing_emits_is_accepted_and_selects_nothing`: the old expectation let a wait end at its timeout |
| With no flag nothing reaches the host, and a lane's row needs `os` | `flui-driver`'s `without_a_grant_no_row_reaches_the_host`, over the table; `the_os_path_is_refused_without_a_lane_on_every_row_that_plays_input`; the `const` assertion in the table's macro |
| The core set | `flui-protocol`'s `the_core_set_is_the_thirteen_tools_mcp_lists_by_default`, which exists, with `window.log` for `app.launch`: the old list let a model start a process by default |
| Every tool writes four hints from its row | `flui-driver`'s `every_tool_writes_all_four_hints_from_its_row` |
| The list is one for every connection, in table order, within its budget | `the_tool_list_is_the_same_on_every_connection_and_in_table_order`; the spec's token-size test of the listed schemas |
| Both eras are served | `a_stdio_client_of_either_era_lists_and_calls`; `an_unsupported_revision_is_answered_with_the_supported_ones`. Whether `rmcp` serves both on one process is established by the first; its `ServerHandler` has `initialize` and `discover`, and if it does not the adapter answers the handshake itself |
| The break is published (§11, question 10) | `flui-protocol`'s `the_wire_schema_is_the_one_its_version_published`, which exists, over the golden schema of the version that brings this record, and that version's `BREAKING` changelog entry |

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
- `rmcp` 3.12.1: `ServerHandler` has `initialize`, `discover`, `list_tools` and `call_tool`;
  its README states 2026-07-28 with compatibility to 2025-11-25 and earlier.
- The Dart and Flutter MCP server's `README.md`: `launch_app` is off by default, and tools are
  enabled by name or category.
- Revisit §8 when a client in use reads `subscriptions/listen` and an app event has a resource
  form; §10's "Not used" when a call outlasts what clients wait for a tool even with `cancel`;
  §5's width if a front end ever serves several runs at once.
