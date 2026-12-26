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
- **A scope on the last page of a run hears a pop of it** (`flui-widgets`): a pop, a swipe or a Back
  takes the shell off with that page, and only the scopes around the shell heard it, or its refusal.
- **A scope that navigates as its page leaves keeps what it opened** (`flui-widgets`): a push or a
  `go` to a route equal to the leaving one, or into the run that leaves, went away with it.
- **A route's panicking hook leaves no popup's result pending** (`flui-widgets`): the value a popup
  was popped with is delivered by the navigator's next change, and one whose own `did_pop` panics
  ends its result with no value. The task awaiting it waited for ever.
