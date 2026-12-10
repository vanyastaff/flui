### Added

- **`flui-protocol`**: `app.process` (protocol 0.43) reads the application's current or last
  process from the run that started it: whether it runs, its exit code or signal, and the last
  100 lines of its standard error (`process::ProcessState`).
- **`flui-cli`**: the MCP tool `app_process`, answered by `flui run --agent` on the desktop, so
  an agent reads how a crashed app ended and the panic it printed after the app's own endpoint
  is gone.
