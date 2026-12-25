### Added

- **`flui-foundation`**: `sync::CrossThreadMutex`, `CrossThreadMutexGuard`, `MappedCrossThreadMutexGuard`, `CrossThreadCondvar` and `WaitEnd`. They are the lock and condvar for state two threads share (ADR-0418): `parking_lot`'s, with the same size, and a lock that does not poison. The condvar waits without a limit, for a time (`wait_for`) or until a deadline.
