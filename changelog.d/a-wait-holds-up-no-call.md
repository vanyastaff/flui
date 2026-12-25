### Changed

- **`flui mcp`**: `wait_until`, `wait_settled` and `wait_frames` hold up none of the calls after them, so
  an agent can wait for what its next call brings about, and one long wait stops neither its other calls
  nor those of the agents that share the server. Every other call is still made once the one before it
  was answered. An event that comes once, right after the wait was asked for, can still be missed. A
  server that keeps traces makes a wait in its order too
  ([ADR-0421](/docs/adr/ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) §7).

### Added

- **`flui mcp`**: a client that gives a call a `progressToken` is told every two seconds that the call
  goes on, or which call it is behind, so a client that ends a silent call lets a long one live.
