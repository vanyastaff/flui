### Added

- **`flui-cli`**: `flui mcp --allow files` lists `dialog_answer_path`, with which a model answers an open file dialog
  with paths of the machine the app runs on. An authority no listed tool needs is refused as the server starts.
- **`flui-cli`**: the tool `session_close`: a model that is done lets the app go at once, where it kept the driver's
  seat until the idle timeout. The app runs on, and the next call connects again.
- **`flui-driver`**: `Driver::restrict_to` takes authorities from a session. A method that needs one it no longer has
  is refused `not_supported`, capability `authority.<name>`, before it reaches the app, and without `os` the
  session has no lane. `mcp::Grant::authorities` names those of the server's connections.
