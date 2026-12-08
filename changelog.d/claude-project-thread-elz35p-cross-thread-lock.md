### Added

- **`flui-foundation`**: `sync::CrossThreadMutex`, `CrossThreadMutexGuard`, `MappedCrossThreadMutexGuard`, `CrossThreadCondvar` and `WaitEnd`. They are the lock and condvar for state two threads share (ADR-0418): `parking_lot`'s, with the same size, and a lock that does not poison.
