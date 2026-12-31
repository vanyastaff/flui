### Added

- **`flui-painting`**: `TextPainter::step_to_side` and `LongTextPainter::step_to_side` say where a caret goes one step to a side of the screen (`LineSide`) over text of either direction, and `reading_direction` says which way a paragraph reads. `painted_edge` says where a range on one line ends on a side. `RenderEditable` in `flui-objects` answers all three of a field.

### Changed

- **`flui-widgets`**: in a paragraph whose words and numbers all read one way, the keys that extend a selection and go to the end of the line follow those words in a field and in a `SelectionArea`, whatever the direction of the application: with English in a right-to-left application Shift+Left selects the letter on the left.

### Fixed

- **`flui-widgets`**: Left and Right in a text field move the caret to the side they name over text that runs against the line, by character and by word. An arrow without Shift leaves a selection on one line at the end painted on its side.
