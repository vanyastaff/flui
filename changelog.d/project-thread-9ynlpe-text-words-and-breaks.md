### Fixed

- **`flui-widgets`**: a word key (Ctrl or Option with an arrow, Backspace or Delete) and a double tap in
  an obscured `EditableText` take the whole text for one word, as a long press does. The word keys
  stopped at the hidden words' edges, which showed where they are, and a double tap selected one
  character.
- **`flui-widgets`**: line breaks an input method writes into an `EditableText` go in as a paste's do:
  none in a field of one line, each a line feed in a field of many. A field of one line stored them and
  showed only the text before the first.
- **`flui-painting`**: `word_boundary` on an empty line answers an empty range, and at the start of an
  indented line its indent. It answered the line break above, so a double tap and a letter joined the
  two lines.
