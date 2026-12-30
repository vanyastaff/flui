### Added

- **`flui-animation`**: `AnimationController::animate_to_at_once` starts a run that answers an input: its first frame already moves, by the interval `MotionClock::set_frame_interval` states or the time since the frame before if that is less.

### Fixed

- **`flui-widgets`**: a notch of a wheel moves the page in the first frame after it, and a wheel turned a notch every frame no longer holds the page still until it stops.
