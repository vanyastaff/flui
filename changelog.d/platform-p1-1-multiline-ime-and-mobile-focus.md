### Added

- Implement UIKit floating-cursor methods (`beginFloatingCursorAtPoint:`, `updateFloatingCursorAtPoint:`, `endFloatingCursor`) in `FluiTextInputView` backed by a pure `FloatingCursor` gesture state machine.

### Changed

- Route Android `FluiInputConnection.performContextMenuAction` (Cut, Copy, Paste, `pasteAsPlainText`, Select All) through `FluiView.nativeImeEditCommand` (`PROTOCOL = 12`) to `TextStore::perform_edit_command` in order after preceding mirror edits, applying concealed clipboard writes, protected-field rules, and ADR-0337 cut semantics uniformly (ADR-0348 §5).

### Fixed

- Defer Win32 TSF document reopen and Wayland/Linux `zwp_text_input_v3` re-enablement on `TextStoreObserver::status_changed` until active IME composition ends, preserving in-progress preedit across widget rebuilds.
- Compute multi-line horizontal bounds from the union of line boxes in `EditableTextStore::rect_for_range` and match vertical line bands before horizontal distance in `EditableTextStore::index_at_point`.
