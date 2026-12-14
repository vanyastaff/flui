### Fixed

- `ObservedBy::under_scrollbar` now tracks whether an enclosing `Scrollbar` is actively observing this scroll view and schedules a rebuild when ownership shifts, so two scroll views under one `Scrollbar` both display scrollbars.
