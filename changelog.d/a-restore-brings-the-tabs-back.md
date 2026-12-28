### Added

- **`flui-widgets`**: an application reopens with the stacks of the tabs it did not show.
  `RouterHandle::parked` reads them beside `stack`, as `ParkedRun`s, and `Restore::park` takes each
  back, or answers a `ParkedRunError` for one that no longer fits; the rest of the restore stands
  (ADR-0443 §4).
