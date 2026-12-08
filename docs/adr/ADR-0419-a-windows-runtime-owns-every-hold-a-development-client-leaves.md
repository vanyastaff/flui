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
| A subscription | the conversation | with it | `agent/dispatch.rs:551`; `ui_runtime/agent_events.rs:35` |
| The animation clock's rate | the window, with no holder | never: an app whose driver went with the rate at zero stays frozen | `ui_runtime/agent_serve.rs:676`; `presentation/motion.rs:107` |
| The build status | the window, with no holder | at the next report | `crates/flui-runtime/src/build_overlay.rs:63` |

Around them:

| Fact | Evidence |
|---|---|
| The owner's inbox is bounded (256 commands) and refuses a command when full, which is why a lease's release travels beside it | `ui_runtime/mod.rs:78`; `ui_runtime/construct.rs:125`; `ui_runtime/commands.rs:410` |
| A release is taken after the commands of the drain that counted it, so a call a later driver sent before that drain runs before the earlier driver's release | `ui_runtime/commands.rs:578`; `ui_runtime/agent_input.rs:913`, `:926` |
| A conversation frees the driver's seat before its leases are dropped: `Drop for Session` runs, then its fields go | `agent/session.rs:555` |
| `flui mcp` dials again inside a call and tells its caller nothing: a broken connection is replaced, and a call that does not change the app is sent again | `crates/flui-cli/src/agent/mcp.rs:482`, `:541` |
| The CLI's client queues incoming lines without a bound, and `flui mcp` reads them only while a request waits | `crates/flui-cli/src/agent/client.rs:111`, `:170` |
| A recording's and a subscription's number is counted from 1 on each connection, so a number names another recording on the next | `crates/flui-protocol/src/record.rs:88`; `events.rs:89` |
| A window's handle is its presentation's number and an element's is its node's generational id: both start again in the process that replaces the app | `ui_runtime/agent.rs:424`; `crates/flui-protocol/src/tree.rs:131` |
| `recording.start`, `perf.start` and `events.subscribe` are `read_only` rows that leave state: a start that timed out is answered retry `soon`, and the retry starts a second | `crates/flui-protocol/src/method.rs:77`, `:514`, `:547`, `:553` |
| The shipped server speaks the handshake revisions only, declares tools only, and writes one or two of the four hints | `mcp.rs:52`, `:146`, `:166`, `:212` |
| `app.launch` is a core row and takes any executable with arguments | `method.rs:585`; `crates/flui-protocol/src/session.rs:283` |
| Four shipped tools hold state as observers: `flui record` a recording, `flui perf record` a span, `flui run` the build status and a subscription to its reloads | `crates/flui-cli/src/commands/record.rs:62`; `commands/perf/record.rs:65`; `agent/build_report.rs:71`; `agent/reload_outcome.rs:173` |
| MCP 2026-07-28 has no session: the tool set "MUST NOT vary per-connection", a server "cannot rely on implicit per-connection state", and an omitted hint reads as destructive and open-world | `server/tools`, "Capabilities" and "Stateful Tools"; `schema`, `ToolAnnotations` |

Two designs of this record were read with ADR-0403 and withdrawn. The first let the connection
own what it started and the window keep the clock and the build status, and derived the hints
from the effect alone. The second gave a `WindowLease` a record of what it held with the
clock's earlier rate to restore, named a holder on the build status, and kept a ledger of held
kinds in the MCP adapter that it reported once after a redial. Each reading of the second
found one more order of events in which the lease, the ledger, the holder the state named and
the restore disagreed: a release against a call queued behind it, two holders whose lives
overlapped, a restore that undid what the next holder had set.

Scope: `flui-protocol`'s method table and envelope, `flui-view`'s agent seam, `flui-runtime`'s
agent service and the agent side of `UiRuntime`, `flui-driver`'s `mcp` adapter and `flui-cli`'s
`flui drive` and `flui mcp`. No method's name changes.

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

| Target | Bar |
|---|---|
| What a lease's end leaves in its window | nothing, after one owner turn |
| Places of the owner's inbox an open lease reserves | 1 |
| Lines a client that does not read can make a front end queue | 64 |
| A number the app mints for a handle | under 2^53, exact in a JSON reader that holds a double |
| What a qualified reference adds to a handle | 8 characters |
| Tools listed with no flag | 13 |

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
9. A `leaves` column the compiler ties to the handler and to a function of the parameters, and
   the authority a row needs (chosen).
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
its leases on the owner thread, and a hold is stored nowhere else:

```rust
// flui_view::dev_agent
/// One client's standing in one window. `Send`, not `Clone`: one holder, one end.
pub struct WindowLease { /* the window, the lease's id, the place its end is sent with */ }

impl AgentWindow {
    /// Ask the window for a lease. The owner admits it (§2).
    pub fn lease(&self, role: ClientRole) -> Result<AgentAnswer<WindowLease>, ErrorObject>;
}
impl WindowLease {
    pub fn call<M: WindowMethod>(&self, params: M::Params)
        -> Result<AgentAnswer<M::Output>, ErrorObject>;
    pub fn subscribe(&self, filters: Vec<EventFilter>)
        -> Result<AgentAnswer<AgentEvents>, ErrorObject>;
    pub fn record(&self, params: RecordParams)
        -> Result<AgentAnswer<AgentRecording>, ErrorObject>;
}

// flui_runtime::ui_runtime::agent_lease, owner thread only
pub(crate) struct Leases { driver: Option<DriverLease>, observers: Vec<ObserverLease> }

/// What a lease that only observes can hold.
struct ObserverHolds {
    span: Option<PerfSpan>,
    recordings: Vec<RecordingTap>,
    subscriptions: Vec<Subscriber>,
    overlay: Option<BuildStatus>,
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
  names and the sweep that finds a recording whose reader went are deleted in the change that
  builds this section. A conversation holds one lease for each window it has called, opened
  with its hello's role on first use; an in-process connection (ADR-0400) holds one the same way.
- **An observer cannot hold input or a clock rate.** The type has no field for either. The
  method table states the same from the other side: a row whose hold is `Input` or `Clock` has
  an effect that changes the app, by a `const` assertion in the table's macro, and
  `ClientRole::may_call` already refuses an observer such a row (ADR-0395 §1).
- **The window reads a hold; nothing is restored.** The clock runs at the driver lease's rate
  while that lease holds one and at the presentation's own rate otherwise. Only the agent sets
  the rate (`presentation/motion.rs:120`, in `apply_motion`, is the one caller of `set_rate`
  outside tests and documentation examples), so the rate with no hold is a constant of the
  presentation, not a saved copy. The window draws the build status
  reported last among its leases' and none when no lease holds one. A lease that ends takes
  its values out of the table, and the next read finds what is left.
- **Bounds.** A window admits at most 8 leases and a runtime 32; one more is refused `busy`,
  retry `soon`. A lease holds one span, 4 recordings and 16 subscriptions; a window keeps its
  64 subscriptions and 8 spans, and a runtime its 8 recordings, of which observers' leases
  hold at most 6, so a driver's `recording.start` finds a place. The runtime counts them from
  the lease tables when it admits one, since the lease states its role: no counter is kept
  beside them. `Limits::recordings` and `Limits::subscriptions` leave the service.
- **What else ends a hold.** The row that releases it (`input.release_actions`, `perf.stop`,
  `recording.stop`, `events.unsubscribe`, `clock.set` to the presentation's own rate,
  `overlay.show_build_status` with `succeeded`); the window's close, which ends every lease in
  it; and the runtime's drop. A recording that ended by itself is kept by its lease, with what
  it came to, until `recording.stop` names it or the lease ends.
- **An event that is no window's.** A subscription that selects `app.reloaded` reads the
  service's bounded log of process events through a cursor of the conversation
  (`crates/flui-runtime/src/agent/process_events.rs`). The cursor is the reader's, holds
  nothing in a window and goes with the conversation; `session.holds` lists its number (§6).

### §2. A lease opens and ends by a command of the owner's inbox

```rust
// flui_runtime::ui_runtime::commands
/// One place of the owner's inbox, taken before its command exists. Not `Clone`. The owner
/// frees the place when it takes the command, and a permit dropped unsent frees its own.
pub(crate) struct InboxPermit { /* the inbox's count of free places */ }

impl UiCommandSender {
    /// `ChannelFull` when every place is taken.
    pub(super) fn reserve(&self) -> Result<InboxPermit, CommandSendError>;
    /// Cannot be refused for room. `OwnerGone` when the runtime has dropped.
    pub(super) fn send_reserved(&self, place: InboxPermit, command: UiCommand)
        -> Result<(), CommandSendError>;
}

pub enum UiCommand {
    // …
    /// Admit a lease on the addressed presentation and answer with it.
    AgentLeaseOpen { presentation_id: PresentationId, role: ClientRole,
                     end: InboxPermit, reply: Reply<WindowLease> },
    /// End a lease: release everything it holds, in this owner turn.
    AgentLeaseEnd { presentation_id: PresentationId, lease: LeaseId },
}
```

Every command enters the inbox with a permit: `send` is `reserve` then `send_reserved`, and the
channel has the capacity the permits count, so a command sent with a permit always has room.

- **Open.** `AgentWindow::lease` reserves two places, one for the open and one the lease keeps
  for its end, and is refused `busy`, retry `soon`, when it cannot. The owner admits the lease
  when it takes the command: it mints the id from an `IdMint` of the window, never reused, puts
  the lease in the table and answers with the `WindowLease`, which carries the second place
  as a value of the port's that `flui-view` does not open (`AgentPort` is the seam, and the
  permit's type stays in `flui-runtime`).
  The window has one driver's seat: an open as `driver` while a driver lease is in the table
  is refused `not_driver`, retry `soon`, and its place is freed. Whether the seat is free is
  read by the owner from the table, in the order the inbox gives, so a wire driver and a test's
  in-process connection cannot both hold it.
- **End.** `Drop for WindowLease` sends `AgentLeaseEnd` with the place it kept. It cannot be
  refused for room. It follows every call the lease sent: a call borrows the lease and has
  enqueued its command when it returns, and the drop needs the lease no longer borrowed, so the
  compiler and the queue's order place the end last. It precedes every command sent after the
  drop, the next driver's open among them. A `WindowLease` the owner answered to a caller that
  had already gone is dropped where the answer is, and ends the same way.
- **One owner turn.** The owner takes the lease out of the table first, then releases what it
  held, in the order one function states, whose body names every field of `DriverHolds` and
  `ObserverHolds` with no `..`, so a kind added later does not build until its release is
  written: contacts cancelled and keys lifted, the latest first, and the gesture under way
  taken back; the queued injections and held acts answered `gone`; the clock's rate; the span;
  each recording's tap, with no `end` row; each subscription; the build status. The table is
  committed before any of it runs (ADR-0287), each kind is released under `FirstPanic` so a
  handler of the app that panics on a cancelled contact does not keep the rest held, and the
  first panic continues after the last release. A request of the lease still parked (a wait, a
  read parked for the next scene) has no reader and is dropped unanswered, as it is today.
- **A window that closed, a runtime that dropped.** The close ended every lease in the window;
  an end that arrives after it names a presentation that is gone and is dropped as stale, and
  one sent to a runtime that dropped is `OwnerGone`: in both, nothing is held.
- **The seat of ADR-0288 §8 stands, restated whole.** The hello names what its client may do:
  `Hello.role`, a `ClientRole` of `driver` (the default) or `observer`. One conversation holds
  the service's driver seat at a time; a second driver's hello is refused `not_driver`, retry
  `soon`, and closed. An observer reads, subscribes and annotates beside the driver: its hello
  lists only the methods it may call, a call of its that changes the app is answered
  `not_driver`, and it never claims the exit on disconnect. When the driver's conversation
  ends it ends its leases and then frees the seat (`Session`'s drop lets go of its requests,
  subscriptions, recordings and leases before it releases its conversation), so the next
  driver's first open queues behind the last one's ends; with the obligation of ADR-0288 §5
  the obligation runs and a later driver's hello is answered `shutting_down`. The service's
  seat admits a conversation; the window's seat owns what a driver holds. They cannot disagree
  to a driver's harm: a window whose seat is still taken answers `not_driver`, retry `soon`.

### §3. A row says what it leaves and what it needs

```rust
// flui_protocol::method
pub enum Leaves {
    /// Nothing outlives the answer.
    Nothing,
    /// Plays through, sets or releases the lease's hold of this kind. Never makes one.
    Touches(Hold),
    /// Can make a hold of this kind that was not there.
    Makes(Hold),
}

/// What one call does to the hold its row names, read from its parameters alone.
pub enum Change {
    /// Leaves the hold as it found it: a gesture that lifts what it pressed, a clock's step
    /// or read.
    Passes,
    /// Sets the lease's one hold of the kind to what the parameters say. A repeat leaves the
    /// same.
    Sets,
    /// Makes a hold that was not there. A repeat is refused or makes a second.
    Makes,
    /// Lets the hold go. A repeat finds none.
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
    // NAME, SERVED_BY, EFFECT, TIER, Params, Output as they are
    const LEAVES: Leaves;
    const NEEDS: Option<Authority>;
    fn change(params: &Self::Params) -> Change;
    /// Whether this call may be sent again when its answer did not arrive (§4).
    fn repeats(params: &Self::Params) -> bool {
        !Self::EFFECT.changes_app() && !matches!(Self::change(params), Change::Makes)
    }
}
```

A row of the table gains two words after its effect, `leaves nothing`, `touches <Hold>` or
`makes <Hold>`, and `needs <Authority>` where it needs one. The macro writes `change` for a row
that leaves nothing (`Passes`); a row that touches implements `Touching::touch`, whose return
type has no `Makes`; a row that makes implements `Making::change`. A row not declared to make
a hold cannot say that a call made one.

| Row | Leaves | `change` |
|---|---|---|
| `input.inject`, `input.perform_actions` | makes `input` | `Makes` when the sequence ends with a contact down or a key pressed, else `Passes` |
| `input.release_actions` | touches `input` | `Releases` |
| the gestures that play input: `element.tap`, `double_tap`, `long_press`, `drag_to`, `fling`, `swipe`, `pinch`, `press_keys`, `type_text`, `scroll_until_visible` | touches `input` | `Passes`: what a failure part of the way leaves down is the lease's, and its answer's `partial` effect counts it |
| `clock.set` | touches `clock` | `Sets` with a rate, `Releases` with the presentation's own rate, `Passes` with a step or neither |
| `overlay.show_build_status` | touches `overlay` | `Releases` for `succeeded`, else `Sets` |
| `perf.start`, `recording.start`, `events.subscribe` | makes `span`, `recording`, `subscription` | `Makes` |
| `perf.stop`, `recording.stop`, `events.unsubscribe` | touches the same | `Releases` |
| every other row | nothing | `Passes` |
| `app.launch` | nothing, needs `launch` | |
| `session.attach` | nothing, needs `attach` | |
| each row a lane serves | needs `os`, by a `const` assertion | |

`clock.set` stays one row (ADR-0403 §1): the column is the row's bound and `change` is the
call's fact, so a read of the clock is not treated as a hold.

The runtime's dispatch is generated from the same words, as ADR-0395 §1 did for an annotating
row. A row that leaves nothing is served through `Serve`, whose context reaches no lease. A
row that touches or makes `K` is served through a trait whose handler is handed the caller's
hold of kind `K` and no other, so a method declared to leave nothing that would keep state does
not build, and neither does one that would keep it outside its lease.

### §4. One rule for a call that is sent again

`Method::repeats` is the rule, and four places read it: the server's timeout answer,
`flui-driver`'s connection, a front end's redial over a broken connection, and the test
generator of a trace.

- A call with no answer within its budget (`reply_timeout` plus what the window may hold it
  for) is answered `timeout`: retry `soon` when it repeats, and `may_have_run` with retry
  `never` when it does not. A call that changes the app may have run. A call that makes a hold
  may have made it: `session.holds` (§6) says whether, on the same connection.
- A call whose connection broke before its answer is sent again on a new connection only when
  it repeats. The lease it was asked through has ended, so what it made is gone; the caller is
  told the connection was replaced (§7) and asks again itself.
- Against today's rule (`!changes_app()`) three rows change: `perf.start`, `recording.start`
  and `events.subscribe` stop being retried. A build status, which sets, is still sent again.

This restates the rule of three records whole.

*ADR-0288 §4, order and bounds.* Requests run in order, one at a time, so an act followed by a
read reads the act's effect. A conversation holds at most `Limits::queue` requests, waiting,
running and answered but not yet transmitted; one more is answered `busy`. A request answers
`timeout` at `reply_timeout` plus what the window may hold it for, by the rule above. Events
are taken between answers, in turn from each stream, while fewer than 64 lines wait to be
transmitted; a stream not read keeps its events and counts the ones it has no room for. More
than 1024 lines waiting means the client is not reading, and the conversation closes. A window
too busy to give a subscription its stream is asked again 20 ms later.

*ADR-0395 §4, a call that timed out.* The paragraph above replaces it: the predicate is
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

pub struct HelloReply { /* … */ pub epoch: Option<Epoch> }

/// A handle as a front end shows it to a caller that outlives its connection:
/// `k7f2m9a/w1/e12`, seven characters of lower-case Crockford base 32 and a `/`.
pub struct Qualified<H> { pub epoch: Epoch, pub handle: H }
```

- The host draws the epoch from the operating system's random source when it builds the
  `ServiceConfig`, once for the service's life, and every hello reply names it. A request line
  may carry `epoch` beside `id`, `method` and `params`. A request whose epoch is not the
  service's is answered `stale`, retry `never`, with a handle of kind `process`, before its
  parameters are read: no handle and no journal cursor in it is looked up.
- `flui drive` and `flui mcp` print every handle qualified (a window, an element, a recording,
  a subscription) and accept none unqualified; a call that names handles of two epochs is
  refused `invalid_argument` by the front end. They send the epoch of the handles a call names
  and none for a call that names no handle. A journal is read through its window's handle, so
  a cursor is checked with it. Inside a snapshot a node keeps its bare `e12`; the tree's
  `window` carries the epoch.
- A handle of the same run stays the app's (ADR-0238 §4): an element or a window named by one
  connection is valid on the next and for another client, which is what lets one command use
  the handle another printed. A lease is not part of a window's or an element's handle.
- The service mints a recording's and a subscription's number, one mint for each kind and the
  service's life (`AtomicIdMint`, since conversations run on several threads), below 2^32. A
  number names one hold in that run and is found only in the conversation whose lease holds
  it: from any other it is `unknown_handle`, as it is today for a recording.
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
    /// Subscriptions that select an event of the app's, no window's (§1).
    pub app_subscriptions: Vec<u64>,
}
pub struct WindowHolds {
    pub window: WindowId,
    pub contacts: u32,
    pub keys: u32,
    pub gesture: bool,
    pub clock_rate: Option<f64>,
    pub span: bool,
    pub recordings: Vec<u64>,
    pub subscriptions: Vec<u64>,
    pub build_status: bool,
}
```

The conversation asks each window it has a lease on, through the lease, so the answer follows
every call sent before it. `WindowHolds` is built from the lease's record with every field
named. It is the instrument for three claims: what a call that timed out made (§4), what a
test left at its end (ADR-0400 §7), and what a command or a model holds now. A front end
answers the question by calling it and keeps no list of its own.

### §7. A front end whose caller outlives its connection

**`flui mcp`.** The adapter holds one connection to the app, opened on the first call, and
one to the run endpoint (ADR-0401 §4). It connects as `observer` under `--read-only` and as
`driver` otherwise, for the life of the process: a role is not changed on a connection. Its
state is the two sockets, the output directory and one flag.

- A call on a broken connection dials again. It is sent again when it repeats (§4); otherwise
  its failure is returned.
- The first result returned on a connection that replaced an earlier one opens with a text
  block and carries `_meta["dev.flui/connection"] = "replaced"`: the app released everything
  the earlier connection held (the kinds of `Hold`, listed from the vocabulary), and
  `session_holds` says what this one holds. When the epoch changed too it says that the app
  was replaced and every earlier reference is refused. The statement needs no record of what
  was held: §2 makes it true of every lease that ended.
- A client that restarts the server is not told. What tells it is the app: a hold's number
  from another conversation is `unknown_handle`, a reference of another run is `stale`,
  `clock_set` with no field reads the rate, and `input_release_actions` answers what it
  released, which is nothing.

**`flui drive`.** A command connects as an observer for a row an observer may call and as the
driver otherwise, calls once and exits; a driver refused `not_driver` exits 1 with the error.

- Outside a drive session a command sends a row that touches or makes a hold only when
  `change(params)` is `Passes`. A call that would set, make or release one is not sent: the
  command exits 2 with `not_supported`, capability `drive_session`, saying that the hold would
  end with the command. `flui drive call <method> --params <json>` is held to the same
  function, since it has the row and the parameters.
- `flui drive session start` runs in the foreground, holds one driver connection, binds a
  private endpoint as the run endpoint is bound (ADR-0401 §2) and then writes its address into
  the session file as `drive`; it removes the key when it ends. A command that finds `drive`
  calls through it, every row included, under the one lease set the session process holds. It
  serves one request at a time, at most 8 clients that present the session's token, and
  answers the app's answers unchanged. `flui drive session stop` ends it, and its leases with
  it. A `drive` key whose endpoint does not answer is an error that names both commands; a
  command never falls back to dialing the app, which would change what a hold means.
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
  wait for one calls `wait.until`, a request the window holds to its timeout.
- **A recording is a file.** The adapter is the recording's reader: its connection's reading
  thread appends each `recording.row` and `recording.native_line` to
  `<output-dir>/recording-<handle>.jsonl` as it arrives, and `recording_stop` answers the
  summary and a `resource_link` to the file. No row enters the model's context. The file's
  name is a function of the handle, so a stop answered `unknown_handle` after a redial still
  links the rows written before the connection went, and the adapter keeps no table of files.
  A recording keeps no text for a model: the tool's schema has no `keep_text` and a call that
  names it is refused `invalid_argument`, unless the person started the server with
  `--keep-text`.
- **The client's bound.** `flui mcp`, `flui record` and `flui perf record` read through
  `flui-driver`'s connection, and `crates/flui-cli/src/agent/client.rs` is deleted. A line
  that is not the awaited answer goes to the connection's sink on the reading thread, through
  a channel of 64 places that blocks the reader when full. A client that stops reading stops
  its socket, and the app closes a conversation with more than 1024 lines unsent (§4): the
  bound is the app's and the client adds 64 lines to it.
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
}
```

- A tool is listed when its tier is granted, the role may call its row, and its row needs no
  authority or one that is granted. The list is a function of the grant and the table, the
  same on every connection and for the life of the process, in table order.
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
  `window.snapshot`.
- `app.reload` needs no authority: it reaches only the run endpoint of the session's own
  `flui run`, which makes the same build on every save. It is in `control`, destructive and
  open-world.
- `flui drive` holds every authority, since a person typed the command; OS input is still
  announced, with its grace period and `--yes` (ADR-0238 §5).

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
  | `idempotentHint` | the effect does not change the app and the row is not declared to make a hold |
  | `openWorldHint` | the row needs an authority or is the supervisor's, or the server has a lane and the row's hold is `input` |

- **Results.** A method's output is the result's `structuredContent` and its serialized form a
  text block; a screenshot adds image content; a recording's rows are a `resource_link` (§8).
  A method's error is a result with `isError: true` and the error object. An unknown or
  unlisted tool and a malformed request are JSON-RPC errors.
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
| 1 | Who owns what a call leaves; what orders a release against a queued call and two holders | The window's runtime, under the caller's lease (§1). The end is a command behind the lease's own calls and ahead of the next driver's open; a window has one driver lease, so the clock and input have one holder; observers' holds are each lease's own and are read, not restored (§1, §2) |
| 2 | What a row says; which timeouts are retried and which calls sent again | `leaves` and `needs` as columns, `change` as a function of the parameters, tied by the compiler; `clock.set` stays one row (§3). One predicate, `repeats`, with ADR-0238 §5, ADR-0288 §4 and ADR-0395 §4 restated (§4) |
| 3 | A front end that redials | It says the connection was replaced and that everything it held was released, which §2 makes true with no record of holds; `session.holds` answers what is held now; a reference carries its epoch and a request of another run is `stale` (§5, §6, §7) |
| 4 | A front end that connects for each command | It sends a holding row only when the call passes; anything else needs `flui drive session`, whose endpoint the session file names; a read connects as an observer and leaves the seat alone (§7) |
| 5 | Events and recordings over MCP | Journals read with `since` and a recording as a linked file; no `subscriptions/listen`, no resources, no prompts, so nothing is listened to across a redial or an `events.gap`; a filter that can select nothing is refused; the client's queue has 64 places (§8) |
| 6 | What a model may cause | `app.launch` and `session.attach` need an authority and are off with no flag, a lane's rows and the `os` path need `os`, checked at the driver's seam; `app.reload` is in `control`; a recording keeps no text without `--keep-text` (§8, §9) |
| 7 | Hints | Each from the row's effect, `leaves` and `needs`; all four always written (§10) |
| 8 | Revisions | Both eras on stdio; another version is answered with the supported ones (§10) |
| 9 | Observers' recordings, and who counts | At most 6 of a runtime's 8, counted by the runtime from its lease tables, since a lease states its role (§1) |
| 10 | The schema | No value joins a closed union: `Hold` and `Authority` are new unions, `epoch` and the method table's two columns are optional additions, `session.holds` is a row, and no error code or handle kind is added. `app.launch`'s and `window.log`'s tiers change in the version that makes ADR-0403's respelling, in the same `BREAKING` entry if the schema test counts a row's tier, and with nothing owed if it does not. A later kind of hold is a value added to `Hold`, weighed by ADR-0342 in the record that brings it |

Of what ADR-0403's last reading tracked, this record settles the third item: the three rows
that start a hold are no longer retried (§4).

### §12. What this record replaces once it is accepted

Until then it supersedes nothing. On acceptance:

- ADR-0238 §5's sentence on resending, already replaced by ADR-0395 §4, and §9 whole (§4,
  §10 here).
- ADR-0239 §5's first sentence, "The connection owns what it pressed" (§1, §2).
- ADR-0288 §4 and §8 whole (§4, §2). In §9: that what a sequence leaves held belongs to an
  `InputLease`, that the window takes input "through a lease only" and answers it
  `invalid_argument` through `AgentWindow::call`, that a dropped lease is recorded on the
  port and counted before the drain, and that a `Session` holds one lease for each window it
  injected into (§1, §2). In §11: that a recording's number is the connection's, that the
  connection going removes the tap, and the bound of 4 for each connection (§1, §5). How input
  plays and what a recording holds stand.
- ADR-0395 §2's sentence that the window draws the latest report, and §4 whole (§1, §4).
- ADR-0403 §3's core set and `app.launch`'s tier; §5's row for the two events nothing emits,
  with its test; §7's last sentence (§8, §9, §10).
- In the driver spec: R28a's core set, R29's refusal of an older revision, and R30's "without
  a daemon", which holds for every call that leaves nothing.

### Consequences

- Good, because a client that goes leaves nothing: a frozen clock, a stale build chip, a span,
  a tap and a pressed key end in one owner turn, whichever way the connection ended.
- Good, because no order of two clients' events needs a rule: the inbox orders them.
- Good, because a front end holds no copy of the app's state, so none can be stale.
- Good, because the dispatcher's list of leased method names, the port's released list, the
  count before the drain and the recording sweep are deleted.
- Good, because a retried start no longer makes a second recording, and a reference from a
  replaced app is refused where it was taken for another node.
- Good, because a model's default list reaches one app and starts nothing.
- Bad, because every command of the inbox takes a permit, on the signal-write and
  accessibility paths too, and an open lease keeps one place of 256.
- Bad, because a lease is asked for and answered before the first call to a window.
- Bad, because a handle a model or a shell holds is eight characters longer, and the Rust
  front end and the other two spell a handle differently.
- Bad, because a command that sets a clock rate or starts a span needs a second process.
- Bad, because a model cannot follow an event as it happens: it polls a journal or waits.
- Bad, because a client that restarts the server learns of the loss only from the app's
  answers to its next calls.
- Bad, because `flui run`'s build status goes when `flui run` does, and comes back only with
  its next report.
- Neutral, because one driver is still one: `flui mcp` and a `flui drive` that acts cannot
  both drive, and the second is told `not_driver`.

### Confirmation

Every test below is to be written by the change that builds its section, except where a row
names one that exists.

| Rule | Held by |
|---|---|
| A hold has one home | the compiler: `ObserverHolds` and `DriverHolds` are the only fields that keep a client's state, and the release names each with no `..` |
| An observer holds no input and no clock rate | the compiler (`ObserverHolds`), and `flui-protocol`'s `const` assertion that a row whose hold is `input` or `clock` changes the app |
| A lease's end releases everything in one owner turn | `flui-runtime`'s `a_lease_end_releases_every_hold_in_one_owner_turn`, a lease holding one of each kind |
| The end follows the lease's calls and precedes the next driver's | `a_lease_end_runs_after_every_call_the_lease_sent`; `a_new_driver_finds_nothing_the_last_one_held`, with the second driver's open and call enqueued before the owner's next turn |
| An end is admitted into a full inbox | `a_lease_end_is_admitted_into_a_full_inbox` |
| One driver lease for each window, read by the owner | `a_second_driver_lease_is_refused_until_the_first_ends`, a wire driver against an in-process connection |
| A panic in one release keeps no other held | `a_panic_in_a_release_still_releases_the_rest`, and at two points, the first kept |
| A conversation ends its leases before it frees its seat | `a_conversation_ends_its_leases_before_it_frees_its_seat` |
| The clock and the build status are read from the leases | `the_clock_runs_at_its_own_rate_once_its_lease_ends`; `a_window_draws_the_build_status_reported_last_among_its_leases` |
| Recordings are counted from the lease tables | `observers_hold_six_of_a_runtimes_recordings_and_a_driver_finds_a_place` |
| A row declared to leave nothing keeps no state | the compiler: its handler's context reaches no lease |
| A hold is made only by a row declared to make | the compiler (`Touch` has no `Makes`); `flui-protocol`'s `every_row_states_what_it_leaves`, over `for_each_method!` |
| A call is sent again only when it repeats | `a_call_is_sent_again_only_if_it_neither_changes_the_app_nor_makes_a_hold`, over the table with parameters of each change; `flui-runtime`'s `a_start_past_its_deadline_is_not_retried`; ADR-0395's `a_report_past_its_deadline_may_be_sent_again`, which stays |
| A lane's row needs `os` | the `const` assertion in the table's macro |
| A request of another run is refused | `flui-runtime`'s `a_request_of_another_epoch_is_refused_before_its_parameters_are_read`; `flui-cli`'s `a_handle_one_command_printed_is_refused_once_the_app_is_replaced` |
| A hold's number is never reused in a run | `a_recordings_number_names_one_recording_for_the_services_life` |
| `session.holds` answers the lease's record | `session_holds_lists_what_each_lease_holds`, after one call of every holding row |
| A redial is said once, from no record | `flui-driver`'s `a_replaced_connection_is_said_on_the_next_result_and_only_there` |
| A command outside a session sends no call that changes a hold | `flui-cli`'s `a_command_that_would_change_a_hold_is_refused_outside_a_drive_session`, over the table, `flui drive call` included; `a_drive_session_keeps_a_hold_between_two_commands` |
| A command reads as an observer | `a_command_reads_as_an_observer_and_acts_as_the_driver` |
| No tool streams, and a recording is a linked file | `flui-driver`'s `no_tool_subscribes_and_a_recording_is_a_linked_file`; `a_recording_keeps_no_text_for_a_model_without_the_flag` |
| A client queues at most 64 lines | `a_line_waits_for_its_reader_past_sixty_four` |
| A filter that can select nothing is refused | `flui-runtime`'s `a_filter_for_an_event_sent_unasked_or_never_emitted_is_refused`, which replaces ADR-0403's `a_filter_for_an_event_nothing_emits_is_accepted_and_selects_nothing`: the old expectation let a wait end at its timeout |
| With no flag nothing reaches the host | `flui-driver`'s `without_a_grant_no_row_reaches_the_host`, over the table; `the_os_path_is_refused_without_a_lane_on_every_row_that_plays_input` |
| The core set | `flui-protocol`'s `the_core_set_is_the_thirteen_tools_mcp_lists_by_default`, with `window.log` for `app.launch`: the old list let a model start a process by default |
| Every tool writes four hints from its row | `flui-driver`'s `every_tool_writes_all_four_hints_from_its_row` |
| The list is one for every connection, in table order, within its budget | `the_tool_list_is_the_same_on_every_connection_and_in_table_order`; the spec's token-size test of the listed schemas |
| Both eras are served | `a_stdio_client_of_either_era_lists_and_calls`; `an_unsupported_revision_is_answered_with_the_supported_ones`. Whether `rmcp` serves both on one process is established by the first; its `ServerHandler` has `initialize` and `discover`, and if it does not the adapter answers the handshake itself |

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
  adapter's ledger), and each reading found an order in which two disagreed.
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

### 9. `leaves`, tied to the handler and to the parameters, and `needs`

- Good, because the row's bound, the call's fact and the handler's reach are one declaration
  the compiler checks three ways.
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
  `schema` (`ToolAnnotations` and its defaults).
- `rmcp` 3.12.1: `ServerHandler` has `initialize`, `discover`, `list_tools` and `call_tool`;
  its README states 2026-07-28 with compatibility to 2025-11-25 and earlier.
- The Dart and Flutter MCP server's `README.md`: `launch_app` is off by default, and tools are
  enabled by name or category.
- Revisit §8 when a client in use reads `subscriptions/listen` and an app event has a resource
  form; §10's "Not used" when a call outlasts what clients wait for a tool; §5's width if a
  front end ever serves several runs at once.
