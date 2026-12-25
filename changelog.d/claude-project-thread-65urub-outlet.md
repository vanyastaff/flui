### Added

- `Outlet<C>` (`flui_widgets::router`): a `#[nest]` variant's run of consecutive entries shows as one shell page on the Router's navigator, built from the run's bottom entry, and the `Outlet` the shell places shows the run's entries on a navigator of its own. A push that continues the top run adds an inner page and dismisses the popups above the shell, a replacement continues the run below the replaced entry, a deep link opens every level in one frame, and a pop or a Back of an inner page takes its entry off the Router's one stack. A second `Outlet` for a run waits and takes the run over when the first leaves (ADR-0443 §2).

### Changed

- `PageHandle::is_current`, `pop`, `pop_with` and `maybe_pop`: a page on a navigator built in another page is current only while that page is current, up to the outermost navigator (ADR-0330 §3).
- `RouterHandle::go` and `replace` build every page they add before they change the stack: a route's `Clone`, `to_path` or label that panics leaves the stack and the navigators as they were.
