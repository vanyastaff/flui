### Added

- **`PageHandle::maybe_pop_with` hands a refused value back** (`flui-widgets`): it asks the page's
  `PopScope`s as a Back does and answers a `MaybePopped<T>`: `Popped`, or the value again with why
  the page did not leave with it. A scope that hears the refusal reads the value through
  `pop.result()`, and a panic of its callback comes back beside the value (ADR-0443 §6).

### Changed

- **A page's `PopScope`s hear one pop at a time** (`flui-widgets`): a pop a callback makes of its own
  page is heard once every scope has heard the one being told, and `maybe_pop` of that page from the
  callback answers `false`. It called the scopes again from inside the callback, without end when the
  callback asked again on each refusal.
