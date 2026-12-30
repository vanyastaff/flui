### Added

- **`flui-testing`**: `Tester::audit_text_scale(&[1.5, 2.0])` lays the window out with its text at each scale and
  fails with each defect once, with the smallest scale that shows it, or none where a smaller one was not judged
  whole. A scale the window did not settle at, or
  drew no frame at, is no pass. `Tester::emulate` shows the window as for a user with larger text, a light or
  dark appearance, another motion preference or high contrast, on a device too
  ([ADR-0605](/docs/adr/ADR-0605-a-client-emulates-the-users-preferences-as-a-hold-of-its-window.md)).
- **`flui-protocol`**, **`flui-driver`**: `emulation.set_preferences` sets those preferences for a window until its
  client goes, `window.environment` and `session.holds` answer them as `emulated`, and `audit.text_scale` is
  the audit for a script (`flui drive audit text-scale`) and a model (`audit_text_scale`, with `--caps audit`).
  `RecordParams::beside_calls` says that a recording's reader keeps the client's calls too, as a trace does, and
  lets that client emulate while it records. A recording without it and an emulation exclude each other; no
  recording, with it or without, starts while a window is emulated.
- **`flui-painting`**: `TextSizing::at_most` limits a text sizing to a factor of the authored size, the answers of
  a phone's system among them.

### Changed

- **`flui-protocol`**: version 0.101 breaks 0.100. `Hold` gains `emulation`, and the preferences
  `window.environment` answers are those the window was told, by its host or by its driver.
- **`flui-material`**: the title of an `AppBar` is one line, cut with an ellipsis, and grows with the user's text
  size only as far as the toolbar has room for a line of it, on every system. A long title wrapped out of the bar.
