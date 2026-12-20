### Changed

- **`flui-engine`**: SDF rectangle, clip, gradient, image-shader and fragment-program shaders hoist
  screen-space derivatives into uniform control flow and branch over active SDF variants instead of
  evaluating inactive `select` arms, cutting GPU pass time by 47% to 60% on fragment-bound scenes
  without adding pipeline variants.

### Fixed

- **`flui-engine`**: `DrawBatcher::fill_past_box` and `ShaderFillOp` record on the stack without
  warm-frame heap allocations.
