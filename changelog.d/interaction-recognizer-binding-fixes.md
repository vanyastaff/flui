### Fixed

- **`flui-interaction`**: `LongPressGestureRecognizer`, `DoubleTapGestureRecognizer`, and `MultiTapGestureRecognizer` wait for arena acceptance before firing recognition callbacks while clearing pending state cleanly on arena loss, `cancel()`, or drop.
- **`flui-interaction`**: `GestureBinding` now publishes and restores `dispatched_sequence` across coalesced moves, cancellations, and scroll-fed dispatches, clears motion latches when sequences end or are abandoned, retires trackpad scroll-arbitration proxies when sequences drain or close, cleans up reentrantly replaced routes on pointer-down admission, skips retired targets during interleaved hover dispatch, and rolls back drag cursor overrides if the cursor callback panics.
