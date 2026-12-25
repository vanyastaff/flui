### Added

- `Router::<C>::of(ctx)` under the shell of a `#[nest]` variant, in the shell itself and in every page of its `Outlet<C>`, answers a `RouterHandle<C>` of that run: `stack`, `current` and `location` read the child values, and `push`, `replace`, `pop` and `go` move the run's entries and no other, whatever the outer route type is. A replaced bottom entry keeps the shell page and its state. While another entry is above the run, an edit answers the new `RouterError::NotCurrent` and moves nothing (ADR-0443 §2).

### Fixed

- The result of a `push_for_result` into a run no `Outlet` had placed completes with `Ok(None)` when its Router unmounts, also while a `RouterHandle` is still held.
- An `Outlet` that a `GlobalKey` moves to a shell of another Router shows that Router's run; it kept the pages of the one it left when both were their Router's first run.
- A `RouterHandle`'s listeners hear of a pop also when the `push_for_result` it ends wakes a panic.
