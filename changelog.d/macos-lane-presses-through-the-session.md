### Fixed

- **`flui-driver`**: a press, a drag, a turn of the wheel and the repeats of a held key reach the app on macOS 27, whose
  AppKit drops them when they are posted to a process. The macOS lane posts them into the session, so the pointer on the
  screen now moves with a run. It also waits until a window that comes from another space stands still before it aims at
  it.
