### Fixed

- **`flui-native`**: on Windows, the COM objects the host hands the system (the drop target, a
  drag's data object and format enumerator, the text store, the touchpad viewport's handler) are
  `Send + Sync`. A method of the drop target, the data object or the text store that reaches the
  window thread's state answers `RPC_E_WRONG_THREAD` on another thread, where it read `Rc` and
  `Cell` state unsynchronized; the format enumerator and the viewport's handler hold plain data
  and answer any thread. A last release on another thread runs no destructor there: the window's
  thread drops that state at its next use of a slot
  ([ADR-0419](/docs/adr/ADR-0419-a-com-object-of-the-win32-host-is-send-and-sync-and-keeps-owner-state-in-a-slot-of-its-thread.md)).
