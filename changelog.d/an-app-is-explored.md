### Added

- **`flui-driver`**: `Explore` starts an app, taps, types, swipes and presses keys on what it finds until
  something goes wrong, and answers the shortest list of steps found that makes it go wrong again. The
  application's code each step reached leads the search. `Explore::holds` takes a condition of the test's
  own, `Explore::holds_throughout` one on how the app changes in a run, `Explore::avoid` names what no step
  may reach, `Explore::replay` takes a list of steps again, and `FoundDefect::to_test` writes it as a Rust test.
- **`flui-driver`**: `Window::settle` waits until a window has nothing left to do and `Driver::settle` until
  the one on top has, whichever that is by then; `Window::log` reads the failures its app contained,
  `Window::press_keys` presses chords to whatever holds the focus, and `Driver::top_window` answers the
  window opened last.
- **`flui-protocol`**: `SettledParams::new` and `SettledParams::timeout_ms`.
- **`flui-testing`**: `HeadlessHost::pump_past_failures` runs a frame and goes on past what failed in it, as a
  native app's runner does.

### Changed

- **`flui-driver`**: a test generated from a trace writes a long press, a swipe, a fling, a drag to another
  element and keys pressed to the focus as calls of the driver's API, where it sent them as JSON.
- **`flui-driver`**: a call the app itself answered `timeout` to is told from one it never answered:
  `AwaitedCondition::App` beside `AwaitedCondition::Agent`.
- **`flui-driver`**: the header of a trace has no `seed`, which nothing ever wrote.

### Fixed

- **`flui-driver`**: the panic of a handler in a headless app is in its window's log, as in a native one; it
  was dropped, and the app looked well.
- **`flui-driver`**: a headless app whose primary window closed ended with no exit code. It ends with 0 now, and
  with 101 where that window's end panicked.
