### Changed

- **`flui-engine`**: SDF rectangle, clip, gradient, image-shader and fragment-program shaders hoist
  screen-space derivatives into uniform control flow and branch over active SDF variants instead of
  evaluating inactive `select` arms, cutting GPU pass time by 47% to 60% on fragment-bound scenes
  without adding pipeline variants.

### Fixed

- **`flui-engine`**: a clipped fill by a fragment program, and one past its box, record without
  warm-frame heap allocations.
