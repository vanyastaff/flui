### Fixed

- A window that takes several popups away tells every one of them, though the code that hears of
  the window's state or of a popup before it panics.
- A closed window tells nothing to a popup that one of its last changes took away.
- A popup shown again while the window carries out an earlier request of it goes with the window
  as it was at the newer request.
- A window closed by what hears that a popup was refused is asked to show no other popup.
