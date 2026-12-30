### Added

- `SelectionArea` answers the keys that select to an end: Ctrl+Shift+Home and End to the ends of the
  texts, and on macOS and iOS Cmd+Shift with an arrow instead, to the ends of the line and of the
  texts.

### Changed

- On macOS and iOS Shift+Home and Shift+End in a `SelectionArea` select to the ends of the texts, not
  of the line, and Option+Shift with Left or Right goes over the punctuation between words.

### Fixed

- Shift+Left and Shift+Right in a `SelectionArea` go to their side when the selection began in a text
  that reads from the right. They went the other way.
