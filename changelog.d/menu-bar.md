### Added

- **`flui-widgets`**: `MenuBar`, the menus of an application above the content of its window.
  An application names the places every desktop has (`file`, `edit`, `view`, `window`, `help`,
  `settings`, `quit`) and its own menus; the bar arranges them. An entry and its key perform a
  command where the user works, at the widget that had the focus before the menu took it. F10, the
  arrows, letters and Escape work the strip. The messages `MENU_FILE` to `MENU_WINDOW` of
  `WidgetsMessages` name the menus.
- **`flui-widgets`**: `Actions::of_page` says that actions are the page's, so a menu bar performs
  them, by an entry and by its key, in a window nobody has clicked into.

### Changed

- **`flui-widgets`**: a letter typed in an open menu goes to the next item that begins with it.
