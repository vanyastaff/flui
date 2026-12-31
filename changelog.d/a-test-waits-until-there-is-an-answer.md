### Added

- `flui_foundation::testing::eventually` asks a condition until it has a value, with growing pauses and
  a limit, and panics at the caller's line with what never came; `try_eventually` returns the failure.
