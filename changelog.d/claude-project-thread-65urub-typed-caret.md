### Fixed

- **`flui-widgets`**: a caret stands beside the text just typed or pasted, and before the line break that follows it. It stood at the other end of the text where that ran against its paragraph and more text followed, and on the next line where the text ended at a wrap. An input method that asks where the caret is gets the place it is painted at.
- **`flui-painting`**: `painted_edge` answers nothing for an empty range inside a character, and `reading_direction` takes lines joined by U+2028 for one paragraph.
