### Added

- **`flui-native`**: `WhenRunning` says what a launch does that finds its application running, and `CurrentHost::launch_value` reads
  what the process was launched with before its host starts.

### Changed

- **`flui-native`**: BREAKING: `CurrentHost::start_single` takes a `WhenRunning`: `HandOn` is what it did.

### Fixed

- **`flui-app`**: a driver starts an application that keeps one instance while another runs. The process handed its start on to the running
  one and ended before it served its agent, so `Driver::launch`, `flui drive explore` and `app.explore` failed; now it runs beside it.
- **`flui-driver`**: a second press of a held key through the X11 lane reaches the app as the key's repeat. The server drops such a press, and
  the lane told it as sent; now it waits for the repeat of the server's own (`Keystroke::Repeat`, `KeyRepeat`), and refuses one the server does
  not make. The Wayland and Android lanes, which repeat no key, refuse it before the first event. On X11, text with the character of a held key no
  longer lets that key go.
