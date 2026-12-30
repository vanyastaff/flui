### Fixed

- **`flui-app`**: a window still waiting, installing or mounting as the application quits fails with
  `OpenError::Quitting`, as documented; it read `OpenError::LoopGone`.
- **`flui-app`**: where the last window stood is stored while an application runs on with no
  window, when its `Storage` answers through the owner; it waited for the next window or the
  application's end.
