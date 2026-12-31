### Fixed

- **`flui-interaction`**: `ScaleGestureRecognizer` now claims the gesture arena on pure two-finger rotation once rotational arc travel exceeds span slop.
- **`flui-interaction`**: `GestureBinding` now detaches only the active contact generation on terminal pointer events, preserving held completed clicks in `GestureArena` when a desktop mouse `PointerId` is reused.
- **`flui-interaction`**: `ScaleGestureRecognizer` no longer inflates multi-finger coalesced frame timestamps when samples from different contacts arrive out of order, preserving accurate release velocities.
- **`flui-interaction`**: `TapAndDragGestureRecognizer` now retires active contact tracking when entering a deferred tap verdict, allowing new contacts and preventing reused-pointer cancellations from aborting already-lifted taps.
- **`flui-interaction`**: `GestureArena::drain_deferred_resolutions` now drains follow-up deferred resolutions queued by verdict callbacks in the same pass.
- **`flui-interaction`**: `GestureArena` now rejects duplicate admission of the same member on uncomposed arenas.
