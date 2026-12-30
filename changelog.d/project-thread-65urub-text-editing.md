### Added

- Outside macOS and iOS a text field cuts with Shift+Delete, copies with Ctrl+Insert and pastes
  with Shift+Insert, and Ctrl+Up and Ctrl+Down move the caret by paragraph, selecting with Shift.
- Cmd+Delete on macOS and iOS deletes on to the end of the line.

### Changed

- `TextEditingController::move_caret_word_left` and `move_caret_word_right`, and with them
  Ctrl+Left and Ctrl+Right, go on from the caret when text is selected; they stopped at the
  selection's edge.

### Fixed

- Shift+Delete outside macOS and iOS deleted the selected text without putting it on the
  clipboard.
- Option+Shift with an arrow on macOS and iOS stops where the selection began when it takes the
  selection back, by word and by paragraph.
