### Added

- **`flui-testing`**: `scenario::Tester` now exposes `storage`, `is_closed`, `is_visible`/`try_is_visible`, and `kill(self) -> Option<MemoryStorage>` on headless runs, `scenario::TestPlatform` adds `request_quit`, `end_session`, `background`/`try_background`, and `foreground`/`try_foreground`, `scenario::TestError` adds `UnpublishedIdentifier`, `NotAPhone`, `InBackground`, and `InForeground`, `scenario::Tester::{mount_in, mount_unobserved}` accept `impl Into<TestWindow>` (with `From<WindowSpec> for TestWindow`), and `scenario` re-exports `InspectNode` and `InspectReading`.
