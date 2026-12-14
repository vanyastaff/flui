### Added
- Cross-target IME composition verbs (`compose`, `try_compose`, `commit_composition`, `try_commit_composition`, `cancel_composition`, `try_cancel_composition`) on `flui_testing::scenario::Tester<C: Connection>`.
- Platform parity methods on `flui_testing::scenario::TestPlatform`: `notify` (`SystemNotice`), `set_window_occluded`, `set_window_execution`, `set_window_insets`, `move_keyboard`, `set_scale_factor`, `request_close`, `is_closed`, `cursor`, `clipboard`, `primary_selection`, and `dispatch_drag_drop`.

### Changed
- Migrated `tests/fixtures/facade_extensions.rs` (`presentation_lifecycle_subscription_runs_through_the_facade`) off deprecated `flui::testing::Tester` onto `flui::testing::scenario::Tester`.

