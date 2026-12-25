### Fixed

- On macOS and iOS an input method that asks for the selection or the marked text while a frame
  holds the field gets the field's last ranges. It was told that no field had focus, and dictation
  could drop what it was about to insert.
- On macOS the candidate window stands by the first line of a composition or a reconverted
  selection that wraps, not by the box around all of its lines.
- On macOS and iOS a range or a caret step that names half of an emoji is taken as the whole emoji
  by every query and edit. A step onto the middle of one left UIKit with a position the field
  refused.
- On Linux a variable font with named instances is found as the system's fallback font for a script.
  Its instance number was read as part of the face's index, so no loaded face matched it.
