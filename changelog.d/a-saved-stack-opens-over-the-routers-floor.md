### Added

- `Router::restore(Restore::new(stack))` opens a saved stack in place of the Router's floor; an empty one opens the floor.

### Changed

- **Breaking:** `Router::new(floor, page)` opens with the pages below `floor` that its path derives (`Routable::back_stack`), as a link to the same path does. A route whose path does not parse back to it opens alone, as before.

### Removed

- **Breaking:** `Router::from_stack` and `RouterError::EmptyStack`: use `Router::new(floor, page).restore(Restore::new(stack))`.
