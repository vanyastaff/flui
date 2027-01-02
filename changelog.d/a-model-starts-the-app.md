### Added

- **`flui-cli`**: `flui mcp --caps control --allow launch` lists `app_launch`, with which a model builds and starts
  the project it works on, on a device it names. A build that fails answers with the compiler's errors, so it is mended
  and launched again; where no line says `error`, the last 20 lines it wrote are the answer. The app ends with `session_close` and with the server, and one a person started is never replaced.
- **`flui-driver`**: `Driver::attached` says what a session reached, as `app.launch` answers it.
- **`flui-protocol`**: `session::AttachReply::new`.

### Changed

- **`flui-driver`**: `mcp::Host` starts and ends the app a model asks for, with `launch` and `end_launched`.
- **`flui-cli`**: `flui run --agent` holds `flui-agent.lock` beside its session file while it lives.
