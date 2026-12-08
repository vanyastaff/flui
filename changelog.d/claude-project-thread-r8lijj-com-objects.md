### Fixed

- **`flui-native`**: on Windows, the COM objects the host hands the system (the drop target, a
  drag's data object and format enumerator, the text store, the touchpad viewport's handler) are
  `Send + Sync`. A call COM makes on another thread answers `RPC_E_WRONG_THREAD` where it read
  the window thread's `Rc` and `Cell` state unsynchronized, and a last release on another thread
  leaves that state for the window's thread to drop
  ([ADR-0327](/docs/adr/ADR-0327-the-native-host-is-owner-local-and-runs-its-io-on-the-runtime-its-creator-hands-it.md) §1).
