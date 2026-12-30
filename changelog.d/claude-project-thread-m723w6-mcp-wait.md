### Changed

- **Agent protocol 0.103**: an app says that it holds a wait, `{"parked": <id>}`
  (`ServerLine::Parked`), before the answer that ends it. An app that speaks 0.103 refuses older clients
  ([ADR-0421](/docs/adr/ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) §7).

### Fixed

- **`flui mcp`**: `wait_until` no longer misses an event that comes once, brought about by the call right
  after it: that call is made once the app holds the wait.
