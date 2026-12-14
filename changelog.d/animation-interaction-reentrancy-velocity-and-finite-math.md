### Fixed

- Added finite guards and overflow-safe normalization in `slop_travel`, `DragGestureRecognizer::{exceeds_slop, begin_accepted_drag}`, `MotionFrame::localize`, and `motion_owner` (`flui-interaction`).
- Added an RAII `DeliveringGuard` in `ProxyAnimation::drain` and panic/re-entrancy containment in `ProxyAnimation::set_parent` (`flui-animation`).
- Sorted window samples chronologically with duplicate coalescing in `VelocityTracker::{compute_weighted, compute_impulse}` and preserved sub-microsecond durations in `two_sample_velocity` (`flui-interaction`).
- Retired `HitTestResult` and `TapContact` through `FirstPanic` on all early exits of `GestureBinding::arm_down`, rolled back speculative `NativeScale` on non-finite `focal_point_delta`, and switched recognizer and `FocusScopeNode` `Debug` impls to `try_borrow()` (`flui-interaction`).
