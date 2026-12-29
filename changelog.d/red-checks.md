### Added

- `cargo run -p red-checks` breaks the code as a test's `Red-check:` diff says and fails when the
  test does not notice. The tests of every crate but `flui-app`, `flui-assets`, `flui-cupertino`,
  `flui-driver`, `flui-engine`, `flui-material`, `flui-native` and `flui-widgets` name their breaks
  this way, and a test there that names one in words alone is refused.
