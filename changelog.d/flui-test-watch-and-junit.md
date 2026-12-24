### Added

- **`flui-cli`**: `flui test --watch` runs the tests a save reaches: those of the programs cargo
  writes anew for it, those that start a program it changed, and those of the package for a file that
  is not built. A save while tests run ends them, and a test that still fails out of a save's reach
  stays named. In a terminal `a` runs every test and `q` ends the watch, but on Windows. `--json` tells
  `test.watch`, `test.change` and `test.written`.
- **`flui-cli`**: `flui test --junit FILE` writes the run as JUnit's XML. A run that was stopped, or
  whose tests do not build, is an error in it.

### Changed

- **`flui-cli`**: `flui test` whose tests do not build says so, with the same exit code 4; it said
  that tests failed.
