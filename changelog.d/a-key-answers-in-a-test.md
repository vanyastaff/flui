### Added

- `flui::testing::scenario`: `TestPlatform::key` hands the window one key event and answers whether
  the application took it, and `focus_manager` is the window's focus manager.
  `resolve_accessibility_action` and `run_accessibility_action` run an action later than it was asked
  for, and `move_assistive_focus` moves the screen reader's cursor.
