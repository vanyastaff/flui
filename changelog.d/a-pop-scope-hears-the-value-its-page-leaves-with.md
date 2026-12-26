### Added

- **A `PopScope<T>` hears the value its page leaves with** (`flui-widgets`):
  `PopScope::<Colour>::returning(child)` on a page declared `returns = Colour` receives
  `pop.result()` as `Option<&Colour>`, before whoever awaits the page's result. A scope of a type
  its page does not return is logged as an error when it mounts, and still vetoes (ADR-0443 §6).

### Changed

- **`PopScope::on_pop_invoked` receives a `PopInvoked`** (`flui-widgets`): read `pop.outcome()`,
  `PopOutcome::Popped` or `PopOutcome::Refused`, where the callback took `did_pop: bool`. A
  `Route` of an application's own receives the outcome and the value in `on_pop_invoked` too.

### Removed

- `PopInvokedCallback` (`flui-widgets`): nothing took it; give `on_pop_invoked` a closure.

### Fixed

- **A panicking `PopScope` callback stops no other** (`flui-widgets`): the page's other scopes hear
  the pop, and the panic resumes afterwards. The first panic kept them from it.
- **A waker of a popup's result may navigate** (`flui-widgets`): it runs after the navigator's
  history is released. It panicked before.
- **A scope on the last page of a run hears its pop** (`flui-widgets`): the shell leaves with that
  page, and only the scopes around the shell heard it.
