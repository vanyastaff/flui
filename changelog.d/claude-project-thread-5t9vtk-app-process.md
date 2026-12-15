### Added

- **`flui-protocol`**: `app.process` (protocol 0.47) reads the application's current or last
  process from the run that started it: whether it runs, its exit code or signal, and the last
  100 lines of its standard error (`process::ProcessState`).
- **`flui-cli`**: the MCP tool `app_process`, answered by `flui run --agent` on the desktop, so
  an agent reads how a crashed app ended and the panic it printed after the app's own endpoint
  is gone.

### Changed

- **`flui-cli`**: a desktop `flui run --agent` that rebuilds on saves pipes the app's standard
  error in human mode too and writes it on to the terminal (byte for byte on Unix, line by line
  on Windows), so the run keeps the tail `app_process` reads. A line over 64 KiB goes out as
  several `run.app.log` events, and as several lines on a Windows terminal, each cut after a
  whole character.

### Fixed

- **`flui-cli`**: a line of the app's output that is not UTF-8 no longer stops `flui run --json`
  from forwarding the rest; it arrives with replacement characters.
