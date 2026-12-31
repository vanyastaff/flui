### Fixed

- **`flui-widgets`**: a text field takes the line breaks of exactly what an input method wrote. It compared the text
  before and after, so a `\r\n` written over a break came as two, a field of one line could keep a break it was sent,
  a break of the application's own between two writes could go, and the caret could stand past it. A break of the
  application that the input method writes over is one it wrote.
- **`flui-widgets`**: an input method that deletes the selected text and leaves the caret before it no longer panics
  the field (`byte range starts at 4 but ends at 1`). The deletion is one step of the undo history.
