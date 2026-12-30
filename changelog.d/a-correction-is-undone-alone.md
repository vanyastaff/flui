### Fixed

- **`flui-widgets`**: a word a keyboard puts in place of a word (autocorrect), a word an input method
  composes again and a text assistive technology sets are steps of their own in a text field's undo
  history, also where the two texts differ by one character. Such a write joined the letters typed or
  deleted beside it, and still does for autocorrect on Android and in browsers without `EditContext`, whose
  hosts report only what differs.
