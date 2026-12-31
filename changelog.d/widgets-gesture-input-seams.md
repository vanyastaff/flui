### Fixed

- **`flui-widgets`**: `SelectionArea` now keeps its secondary-tap recognizer attached with `recognizer_when` so toggling `.no_menu()` mid-click does not strand an in-flight secondary press.
- **`flui-widgets`**: `InteractiveNode` now retires old press recognizers against the outgoing `WidgetStatesController` before migrating state, preventing a new controller from sticking in `WidgetStates::PRESSED`.
- **`flui-widgets`**: Single-line `EditableText` inside a `Scrollable` now abandons touch drag-selection when the enclosing `Scrollable` wins the gesture arena, avoiding accidental text selection and handles during page scrolling.
- **`flui-widgets`**: `EditableText` now allow-lists `PointerButton::PRIMARY` for caret/selection presses (ignoring `BACK`/`FORWARD` buttons) and ends selection drags when `PRIMARY` is released during a chorded press.
- **`flui-widgets`**: `EditableText` now clears in-flight pointer drag and press state when `SelectionUi::Platform` takes over on focus, preventing pointer deadlock if `read_only` toggles on while focused.
- **`flui-widgets`**: `AnchoredDrag` now preserves its `PlaneSource` pipeline when swapping `AnchoredDragController`, keeping nested scroll transforms accurate.
