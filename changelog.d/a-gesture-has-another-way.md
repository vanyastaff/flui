### Added

- **`flui-protocol`**, **`flui-semantics`**: `audit.screen` has the rule `no_alternative`: a drag, a pinch, a double
  tap, a long press, a secondary tap or a force press that no action of its element or around it does the same as
  (ADR-0596). Every `Tester` test ends with it; a test that shows such a gesture on purpose says so with
  `expect_finding`.
- **`flui-foundation`**, **`flui-interaction`**: `PointerGestures`, a set of the gestures a recognizer takes.
- **`flui-widgets`**: on `GestureDetector`, `RawGestureDetector` and `Listener`, `essential_gestures("why")` for a gesture
  that is the point of what it does, such as drawing, and `gestures_offered_by("what")` for one that something else on the
  screen does too.

### Changed

- **Breaking:** **`flui-interaction`**: `GestureRecognizer` has the required method `gestures`: a recognizer says which
  gestures it takes.

### Fixed

- **`flui-material`**: the scrim of an open `Drawer` is a button a reader names ("Dismiss") and meets
  after the panel.

### Removed

- **Breaking:** **`flui-protocol`**: `AuditRule::AlternativeDiffers`, which no application ran. Protocol 0.98.
