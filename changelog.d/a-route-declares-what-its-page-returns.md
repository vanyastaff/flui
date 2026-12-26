### Added

- **A route declares what its page returns** (`flui-widgets`): `#[route("/colour", returns = Colour)]`
  states the type of the value a page is popped with, `()` without it. `Routable::result_type`
  answers it as a `ResultType`, and a `#[nest]` variant answers its child's (ADR-0443 §6).

### Changed

- **A result of another type is refused before the edit** (`flui-widgets`):
  `RouterHandle::push_for_result`, `RouterHandle::pop_with` and `PageHandle::pop_with` answer
  `RouterError::ResultType` or `PageError::ResultType` for a type the page does not return, and
  neither push nor pop. A route pushed with `push_for_result::<T>` needs `returns = T`.
- **`RouteResult<T>` resolves to `Option<T>`** (`flui-widgets`, `flui-material`): `try_take` answers
  `Option<Option<T>>`, and `OpenContainer::on_closed` receives an `Option`.

### Removed

- `RouteResultError` (`flui-widgets`): a value of another type no longer reaches the result.

### Fixed

- **The result of a page belongs to its entry** (`flui-widgets`): a page pushed for a result into a
  run whose `Outlet` has not been built yet, or whose `Outlet` another one replaces, delivers the
  value it is popped with. It resolved to no value before.
- **A waker of a page's result may navigate** (`flui-widgets`): it runs after the navigator's
  history is released. It panicked before.
