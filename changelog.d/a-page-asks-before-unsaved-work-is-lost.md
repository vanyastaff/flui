### Added

- **`flui-platform`**, **`flui-native`**: while a window's content holds its close guard, as a `Persisted` document does
  with an edit that is not written, a browser asks before the page goes and macOS puts the dot in the close button
  (`PlatformWindow::mark_unsaved_work`, ADR-0645).
