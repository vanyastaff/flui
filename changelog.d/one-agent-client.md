### Added

- **`flui-driver`**: `Driver::observe_events` hands each event the app sends to a callback as it
  comes, on the connection's own thread, so none is dropped for want of room and an answer finds
  every event sent before it delivered. `Driver::ended` says why a conversation ended.
  `local_name` names a local endpoint for the side that binds it.

### Changed

- **`flui-driver`**: `app.reload` and `app.process` are called on a session with the `flui run` that
  serves them, and an app that goes in the middle of a call is reported with the method it had not
  answered and whether that may have run.
- **`flui-cli`**: `flui record`, `flui perf record`, `flui perf views` and `flui run`'s reports speak to
  the app through `flui-driver`, as `flui drive` and `flui mcp` do. A command refused by the app
  names the kind of refusal (`busy: a span is running`).

### Fixed

- **`flui-cli`**: `flui record` keeps every row the app admitted before the stop, however slowly
  its output takes them, and says so when it could not.
