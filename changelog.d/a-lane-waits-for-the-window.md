### Added

- **`flui-driver`**: `ScriptedLane::finding_no_window_for` scripts a window that comes to the screen
  late.

### Fixed

- **`flui-driver`**: an input, a capture, a read of the OS tree or an activation through an OS lane
  waits for a window that is not on the screen yet, for as long as an action waits for its element
  (`Driver::set_timeout`). An app answers its driver before its first frame shows the window, and on
  Windows, where another thread draws, the lane answered `NotFound` meanwhile.
