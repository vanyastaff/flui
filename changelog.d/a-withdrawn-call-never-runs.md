### Added

- **`flui-driver`**: `Interrupt` and `Driver::interruptible` stop waiting for a driver's calls from
  another thread, and `Driver::connect` for a connection. The call under way is withdrawn from the app,
  which says within a moment whether it had begun ([ADR-0421](/docs/adr/ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) §4).
- **`flui-protocol`**: `envelope::Cancel` and `envelope::ClientLine`, protocol 0.64: `{"cancel": 7}` withdraws
  request 7.
- **`flui-cli`**: Ctrl-C during a `flui drive` command withdraws the call from the app, says whether it had
  begun and exits 130.

### Changed

- **`flui-driver`**: `mcp::serve` takes the `Interrupt` that ends it and an output it can write from a
  thread of its own, and `mcp::Host::run` the `Interrupt` that withdraws its call.
- **`flui-runtime`**: a request answered `timeout` that its window had not taken never runs, whatever it asks,
  and is retried `soon`; it ran at the window's next turn before.

### Fixed

- **`flui-runtime`**: a press asked for by a client that was killed or lost its connection is not made once
  the window gets to it.
- **`flui-driver`**, **`flui-cli`**: a call the client of `flui mcp` cancels is withdrawn from the app, where it
  went on and only its answer was dropped. A client that leaves during a long call, and a `flui mcp` told
  to end with `SIGTERM` or Ctrl-C, leave a trace with its end. A client that stops reading holds up
  neither.
- **`flui-cli`**: a drive session withdraws the call of a client that went, and one that is interrupted
  no longer waits out the call under way.
