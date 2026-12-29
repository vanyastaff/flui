### Fixed

- The web page of an application writes the `keyboard_shortcut` of a node as `aria-keyshortcuts`, so that a screen reader can say the key.
- A row of a `PopupMenu` publishes every key of its command in the grammar of `aria-keyshortcuts` (`Shift+Meta+S`), and not the first as it is drawn (`⇧⌘S`).
