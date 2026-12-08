### Changed

- **`flui-testing`**: `MemoryStorage`, `WriteHold`, `CommitBarrier`, `ReadHold` and `CopyHold` move from `flui_testing::storage` to `flui_platform::testing`, beside the other doubles of `flui-platform`'s contracts (ADR-0264 §1). `flui::testing` re-exports them as before. `MemoryStorage::for_run`, `kill_run` and `RunId` are public there, for the tester that kills a run.
