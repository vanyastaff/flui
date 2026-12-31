### Fixed

- **`flui mcp`** (`flui-driver`, `flui-runtime`, `flui-protocol`): an event that the call after a wait
  emits is no longer missed. The next call is made once the app said that the wait is queued for its
  window. A request asks for that word with `tells_queued`, and the app answers `{"queued": <id>}`
  before the result ([ADR-0421](/docs/adr/ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)
  §7).
- **`flui-runtime`**: a wait or a gesture whose window takes no turn is refused at the reply timeout,
  `timeout` with retry `soon`, and not at the end of the time it asked to be held for.

### Changed

- **`flui-protocol`**: version 0.104 breaks 0.103. `ServerLine` gains `Queued`, and `Request` gains
  `tells_queued`.
