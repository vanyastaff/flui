### Added

- **`flui-widgets`**: a text field undoes and redoes: Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y, Cmd+Z and Cmd+Shift+Z on Apple
  platforms (`TextHistoryIntent`), and `TextEditingController::undo`, `redo`, `can_undo` and `can_redo`. A step is a word
  typed, a run of deletions, a paste, or what an input method committed.
- **`flui-widgets`**: a text field on macOS and iOS answers the keys the system's own do: Cmd with the arrows and Up and
  Down in a field of one line, Option+Up and Option+Down by paragraph, Cmd+Backspace, and Control with A, E, F, B, P, N,
  V, H, D, K, Y, T and O.
- **`flui-painting`**: `text_boundaries::next_lettered_word_end` and `previous_lettered_word_start`.

### Changed

- **`flui-widgets`**: on macOS and iOS Option with Left, Right, Backspace and Delete passes over punctuation and goes to
  the start of a word or to its end, and Home and End in a field of one line leave the caret.
- **`flui-widgets`**: Ctrl+Home and Ctrl+End move the caret in a field of one line on the other platforms.
