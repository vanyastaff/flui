### Added

- With `FLUI_TEST_RECOMPUTE` set, the end of every headless test compares its settled frame with the
  frame a reassemble computes whole, as `Tester::recompute` does, and fails its `recompute` check
  where they part.
