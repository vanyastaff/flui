### Changed

- **`flui-interaction`**: `LockArbiter::run_deferred_contained` returns `()`: the count of
  attempted grants it returned had no reader.

### Fixed

- **`flui-interaction`**: a gesture observer's window whose wake released its other owners no
  longer unwinds its drop's panic into the arena operation that queued the observations.
