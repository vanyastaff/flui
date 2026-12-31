### Fixed

- `ScaleGestureRecognizer` now claims the gesture arena on pure two-finger rotation once rotational arc travel exceeds span slop.
- `ArenaDriver::detach` now detaches only the active contact generation, preserving held completed clicks in `GestureArena` when a desktop mouse `PointerId` is reused.
- `EventTimeline` no longer re-anchors on out-of-order stamped samples from other fingers in the same pointer frame, preserving multi-finger `ScaleGestureRecognizer` release velocities.
- `TapAndDragGestureRecognizer` now retires active contact tracking when entering a deferred tap verdict, allowing new contacts and preventing reused-pointer cancellations from aborting already-lifted taps.
- `GestureArena::drain_deferred_resolutions` now drains follow-up deferred resolutions queued by verdict callbacks in the same pass.
- `GestureArena` now rejects duplicate admission of the same member on uncomposed arenas.
