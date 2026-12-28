### Added

- `Router::guard` asks one function about each entry a navigation adds, before the stack moves: a push, a replacement, a `go`, a URL the platform opened, and what the Router opens with. It answers `Guard::Allow`, `Guard::Redirect(route)` or `Guard::Refuse`, and reads where the navigation comes from, goes to and why from a `Navigation`. `Guard::map` turns the answer of a nested route type's own function into its parent's. A refused edit answers `RouterError::Refused`, a chain of more than five redirects or one that repeats a location `RouterError::RedirectLoop`, and an edit the guard makes itself `RouterError::InGuard`; an intent is refused with `NavigationRefused::Refused` or `NavigationRefused::RedirectLoop`.

### Changed

- **Breaking:** `RouterHandle::location` and `RouterHandle::current` answer an `Option`: `None` while the guard has admitted nothing for the Router to open, not even its floor.
