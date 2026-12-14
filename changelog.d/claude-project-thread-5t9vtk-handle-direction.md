### Changed

- **`flui-widgets`**: `HandleInfo::text_direction` is now `HandleInfo::direction`, the direction of the run of text at the end the handle moves, read from the paragraph's layout, rather than the direction the `SelectionArea` or `EditableText` reads in. A caret's handle still gets the area's or the field's direction.

### Fixed

- **`flui-material`**, **`flui-cupertino`**: the selection handles of a word read against its line, such as a Hebrew word in left-to-right text or a Latin word in right-to-left text, stand outside the word, in a `SelectionArea` and in a text field alike. Before, each Material drop stood on the side the line's direction gave it, so both pointed into the word.
