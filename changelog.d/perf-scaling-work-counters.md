### Changed

- **`flui-testing`**: `perf::Baselines::hold_scaling` takes each tree's work counters with its
  window's `Cost`, holds them in the tree's baseline file, and fails when the two trees' work
  counters differ, as it already failed on their heap counts and instructions.
