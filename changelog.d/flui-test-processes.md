### Added

- **`flui-cli`**: `flui test` runs each test in a process of its own. A test that hangs is stopped
  at `--timeout` (300 s) with what it started, one that aborts is named, and the rest go on. The
  tests that failed last time run first, and alone under `--failed`. `--retries` names a test that
  passes only when run again, `--shard 1/3` runs one part of three, `--fail-fast` and `-j` do what
  they do elsewhere, and Ctrl-C says what ran. Documentation examples and the tests of another
  target run as cargo runs them, with neither limit nor retry.
- **`flui-cli`**: `flui test --json` tells a test's package, how long it took and how often it ran,
  and `test.plan` how many tests a run holds.

### Changed

- **`flui-cli`**: a filter of `flui test` that matches no test fails the run with exit code 4; it
  passed.
- **`flui-cli`**: `flui test --integration` runs the tests in `tests/` and no unit test beside
  them.
- **`flui-cli`**: `test.failure` of `flui test --json` carries the end of a long output, where the
  panic stands, and no longer its start.
