### Added

- With `FLUI_TEST_CAPTURE_EVERY` set beside `FLUI_TEST_CAPTURE`, a tester's step that returns
  writes its capture too, so a passing run leaves the captures a failing run's steps are compared
  with. Inside a `Tester::measure` window the steps write nothing, so the window counts none of
  it; the window's last step, when it returned and nothing moved the frame after it, writes its
  capture once the window closes.
