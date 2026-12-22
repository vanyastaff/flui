### Added

- **`flui-testing`**: `Tester::attach(connection, spec)` runs a scenario over a window opened
  elsewhere, a running application's through `flui_driver::Driver` among them, so the scenarios one
  `scenarios!` list runs headless run unchanged in a real window. A window whose size, scale, safe
  area or platform is not the spec's is refused with `TestError::WindowMismatch`, which names each
  fact that differs; `Tester::try_attach` returns the error
  ([ADR-0400](/docs/adr/ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)).
- **`flui-protocol`**: `client::Connection` gains `window`, the window it drives, and `end_checks`,
  the checks a test's end may ask of it. An implementation outside FLUI adds `window`.

### Changed

- **`flui-testing`**: a step refused because the connection lacks a capability fails with
  `TestError::NotSupported` instead of `TestError::Agent`.
- **`flui-driver`**: a session over an application still starting waits for its first window, for
  as long as it waited for the application, instead of answering `not_found`.
