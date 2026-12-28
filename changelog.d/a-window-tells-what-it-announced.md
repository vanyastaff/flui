### Added

- **`flui-protocol`**: `Capabilities::events` lists the events an app tells of, and
  `EventName::is_sent_unasked` says which ones no filter selects. The protocol is 0.81.
- **`flui-runtime`**: a window tells a subscriber and a wait of each message it announces
  (`window.announcement_added`).

### Changed

- **`flui-runtime`**: `events.subscribe` and `wait.until` refuse an event that never comes, in place of
  hearing nothing or waiting out the timeout: `window.opened` is `not_supported`, and an event sent
  unasked, `app.reloaded` in a wait or an event of another window is `invalid_argument`.

### Fixed

- **`flui-semantics`**: `window.snapshot` names the revision of the tree it read. So
  `flui_driver::Window::compare_projection` (and `os_tree` on Android and the iOS simulator) reads again
  where the app's tree changed while the operating system's was read, and answers `Busy` for a window
  that changes on every frame, where it compared two moments.
- **`flui-driver`**: the Windows lane makes no touch or pen device before it may act, and asks again
  once it made one.
