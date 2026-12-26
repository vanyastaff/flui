### Added

- `Branches`, which shows the run of a `#[nest("/prefix", branches)]` variant in place of an `Outlet` and keeps the branches it does not show mounted: a tab that comes back has its scroll position, its text and the rest of its pages' state. A branch out of sight takes no pointer, focus or Back, its animations stand still, and its shell is not built again until it is shown (ADR-0443 §4).
