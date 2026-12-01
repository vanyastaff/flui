### Changed

- State the framework shares between threads is locked with `parking_lot`, whose locks do not
  poison (ADR-0408): a panic contained inside one of those critical sections no longer makes every
  later call that takes the lock panic. `DisplayRegistry::mint` no longer documents a panic.
