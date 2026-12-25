### Added

- **`flui-testing`**: `Tester::attach_any` and `try_attach_any` drive the window a connection holds whatever
  its size and scale; `Tester::attach` is still the way to run a scenario in the window it was written for.
  A `TestError` is a `CheckFailure`, so a step recorded in a report is cannot-verify where the target lacks
  what it needed, and names it.
- **`flui-protocol`**: a borrowed `Connection` is a `Connection`, so a `Tester` over `&mut Driver` does a few
  steps between a test's own calls. `Connection::expect_limit` is how long an expectation holds out: over a
  `Driver` it is what `Driver::set_timeout` said, and `flui_protocol::client::EXPECT_LIMIT` otherwise, in
  place of `flui_testing::scenario::EXPECT_LIMIT`.
