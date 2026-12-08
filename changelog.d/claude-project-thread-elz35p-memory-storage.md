### Changed

- **`flui-platform`**: `testing` holds `MemoryStorage`, `WriteHold`, `CommitBarrier`, `ReadHold` and `CopyHold`, beside the other doubles of its contracts (ADR-0264 §1). `flui::testing` re-exports them as before, and `flui_testing::scenario` re-exports `MemoryStorage`, which a `WindowSpec` takes. `MemoryStorage::for_run`, `kill_run` and `RunId` are public there, for the tester that kills a run.

### Removed

- **`flui-testing`**: the `storage` module; its items are in `flui_platform::testing`.
