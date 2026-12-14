### Changed

- **`flui-view`**: a development client asks a window through a `WindowLease`, its one standing
  in that window
  ([ADR-0421](/docs/adr/ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)
  §1, §2). `AgentWindow::lease(ClientRole)` answers the lease once the window's owner admits it:
  one driver lease a window and up to seven observers' leases, a second driver refused
  `not_driver` until the first ends. A runtime admits at most 32 observers' leases and at most
  256 leases of any role over its windows; one more is refused `busy`. `WindowLease::call::<M>`
  takes every window method, and `WindowLease::stream` reads the
  lease's one bounded stream (`LeaseStream`, 1024 lines with an
  `events.gap` for what had no room), where its subscriptions' events and its recordings' rows
  go. `WindowLease::end`, or its drop, ends the lease after every call it sent, never fails for
  room in the inbox and never unwinds; the owner then lets go of everything the lease held in
  one turn: its input, the clock rate it set, the build status it drew, its perf span, its
  recordings and its subscriptions. A window's close ends its leases after each recording's
  `end` row and the `window.closed` event are in their streams.
- **`flui-testing`**: `tester::Tester` and `scenario::Headless` hold the window's driver lease;
  `HeadlessHost::lease(&AgentWindow, ClientRole)` opens a lease for a test that asks a window
  directly.
- **`flui-driver`**: a trace's recording names the window it was started on, and its stop names
  that window and the recording's number there.
- **`flui-protocol`**: in protocol 0.45 a subscription and a recording are holds of one window's
  lease
  ([ADR-0421](/docs/adr/ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)
  §1). `recording.start` answers the window and the recording's number in that window
  (`Recording::window`, required), `recording.stop` names both (`RecordStopParams::window`,
  required), and `events.subscribe` answers the window whose events the subscription selects
  (`Subscription::window`, absent for the app's events). A subscription selects its own window's
  events only: one that names another window, or `app.reloaded` beside a window's events, is
  `invalid_argument`; `app.reloaded` alone is a cursor of the connection's and holds nothing in a
  window. `input.perform_actions` and `input.release_actions` through an observer's lease are
  `not_driver`, where a call without an input lease was `invalid_argument`. A runtime holds at
  most 8 recordings, 6 of them through observers' leases and 4 through one lease; a lease holds
  16 subscriptions and one perf span.
- **`flui-protocol`**: `Recording::new` and `RecordStopParams::new` take the `WindowId`, and
  `Subscription::new` takes the `Option<WindowId>` it selects. `SubscribeParams::new` and
  `method::Hold`, the closed list of what a lease holds (`input`, `clock`, `span`, `recording`,
  `subscription`, `overlay`), are new; nothing reads `Hold` before the method table declares what
  each row leaves. An app speaking 0.45 refuses a client of an older protocol, whose
  `recording.stop` names no window.
- **`flui-runtime`**: `UiCommand::AgentLeaseOpen` and `UiCommand::AgentLeaseEnd` replace
  `UiCommand::AgentSubscribe` and `UiCommand::AgentRecord`.

### Removed

- **`flui-view`**: `AgentWindow::call`, `AgentWindow::subscribe`, `AgentWindow::record`, `AgentEvents`
  and `AgentRecording`; a call goes through a `WindowLease` and its events and rows are read from
  `WindowLease::stream`.
- **`flui-runtime`**: `agent::Limits::recordings`. A lease holds at most 4 recordings and a runtime
  8, counted from the windows' lease tables
  ([ADR-0421](/docs/adr/ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)
  §1).
