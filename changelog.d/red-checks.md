### Added

- `cargo run -p red-checks` breaks the code as a test's `Red-check:` diff says and fails when the
  test does not notice. The tests of `flui-assets`, `flui-interaction`, `flui-objects`,
  `flui-rendering`, `flui-scheduler` and `flui-view` name their breaks this way.
