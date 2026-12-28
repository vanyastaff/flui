### Added

- **`flui-widgets`**: `MenuEntry::submenu`, a menu that opens beside its line in `MenuAnchor`,
  `ContextMenuArea` and `MenuBar`. The arrow of the reading direction opens and enters it, the
  other arrow and Escape leave it one menu at a time, and a pointer opens it as it rests. While
  the pointer goes to an open submenu, the lines it crosses do not close it. The keys of its
  commands work with every menu closed.
- **`flui-platform`**: `PopupShow::child_of` names the popup another one belongs to, and
  `flui-view`'s `WindowPopup::child_of` opens it on every host. The child counts from the corner
  of its parent's page and closes before it.
- **`flui-widgets`**: `GestureAlternatives::named_commands`, each command with the name assistive
  technology offers it by ("Export, CSV" in a submenu). `flui_testing`'s
  `assert_gesture_alternatives` finds commands by it and opens the submenus on the way.

### Fixed

- **`flui-widgets`**: a held key of a menu bar no longer performs a later command that asked for
  the same key.
- **`flui-widgets`**: a menu that was closed while it opened no longer stays on the screen where
  the application panicked in between.
