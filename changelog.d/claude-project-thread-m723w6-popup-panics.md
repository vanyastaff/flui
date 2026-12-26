### Fixed

- A window that takes several popups away tells every one of them, though the code that hears of
  the window's state or of a popup before it panics.
- A closed window tells nothing to a popup that one of its last changes took away.
