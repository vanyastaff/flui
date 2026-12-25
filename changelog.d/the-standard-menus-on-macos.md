### Added

- A macOS application has the standard menu bar with no code of its own: its own menu (About, Services, Hide, Quit), File, Edit, View, Window and Help, in the language macOS chose for it. So Cmd-Q, Cmd-H, Cmd-M, Cmd-W and Ctrl-Cmd-F work ([ADR-0535](/docs/adr/ADR-0535-a-macos-application-has-the-standard-menus-and-its-content-hears-a-key-before-them.md)).

### Changed

- On macOS a key the application binds comes before the menu bar: `Shortcuts` that take Cmd-Q or Cmd-W keep that key from Quit or Close. Cut, Copy, Paste, Select All, Undo and Redo of the Edit menu press their keys in the window, so they do what the application bound to them.
