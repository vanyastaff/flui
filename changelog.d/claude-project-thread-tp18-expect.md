### Added

- **`flui-testing`**: `Tester::attach_any` and `try_attach_any` drive the window a connection holds whatever
  its size and scale, `Tester::attach` still being the way to run a scenario in the window it was written for.
  A `TestError` is a `CheckFailure`, so a step recorded in a report is cannot-verify where the target lacks
  what it needed, and names it.
- **`flui-protocol`**: a borrowed `Connection` is a `Connection`: a `Tester` over `&mut Driver` does a few steps
  and gives the driver back.

### Changed

- **`flui-driver`**: a generated test may be named `expect`.

### Removed

- **`flui-driver`**: `expect`, `expect_soft`, `Expect` and `SoftExpect`. A test waits through a `Tester` over the
  driver (`Tester::attach_any(&mut driver)`, then `expect` with a matcher), or, for one condition of the wire,
  through `Window::wait_until`.
