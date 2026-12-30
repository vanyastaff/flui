### Added

- **`flui-animation`**: `AnimationController::animate_with_at_once` starts a simulation that goes on from what the user did: its first frame already moves.

### Fixed

- **`flui-widgets`**: a scrollable, an anchored drag or a dismissible the finger throws goes on in the first frame after the finger lifts, instead of standing still for it.
