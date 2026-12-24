### Added

- **`flui-runtime`**: `UiRuntime::scene_background` answers what a window's frames clear to.
- **`flui-native`**: `HostWindow::set_uncovered_color` gives a window the colour it shows where its
  frames do not reach.
- **`flui-driver`**: `lane::ios_simulator::display`, a simulator's own displays and the one a window fills.

### Changed

- **`flui-driver`**: `Xcrun::screenshot` and `XcrunCommand::Screenshot` name the display to capture.

### Fixed

- **`flui-runtime`**: on iOS and Android a frame whose text needs sizes from the system is drawn as
  soon as they are answered, in the same refresh. It was shown a refresh later for each round of
  sizes, two for a page of the gallery
  ([ADR-0183](/docs/adr/ADR-0183-explicit-numeric-text-sizing.md)).
- **`flui-app`**: a frame of an iOS or Android window takes the system's text sizes anew when the system changed them
  since the last turn, and is not a refresh late.
- **`flui-app`**: while an iOS window turns, the window's own colour shows beside the frame, where a
  strip of the system's background showed
  ([ADR-0469](/docs/adr/ADR-0469-a-windows-frame-clears-to-the-windows-background-and-a-material-window-clears-to-transparent.md)).
- **`flui-protocol`**: `Report::run` records a scenario none of whose checks could be verified as
  `cannot_verify`, with the capability they all lacked. It was recorded as passed.
- **`flui-driver`**: the iOS Simulator lane captures the display the app is on. On a folded iPhone it
  captured the inner one, black while the device is folded.
