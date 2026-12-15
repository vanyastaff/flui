### Added

- `Outlet<C>` (`flui_widgets::router`): a `#[nest]` variant's run of consecutive entries shows as one shell page on the Router's navigator, and the `Outlet` the shell places shows the run's entries on a navigator of its own. A push that continues the top run adds an inner page, a deep link opens every level in one frame, and a pop or a Back of an inner page takes its entry off the Router's one stack (ADR-0443 §2).
