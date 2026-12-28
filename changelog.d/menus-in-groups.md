### Added

- **`flui-widgets`**: a menu is written from `MenuEntry`: a `GestureCommand` or a
  `MenuEntry::separator`, which stands between two groups and nowhere else. A menu shows the first
  key of each command that performs it, as the platform writes it (`SingleActivator::label`,
  `MenuItem::key`), and that key performs it in the open menu too. It shows the mark of a
  command that is on or off (`GestureCommand::checked`). `MenuStyle` has the colours of the line,
  of the key and of an item that cannot run.

### Changed

- **`flui-widgets`**: `ContextMenuArea::try_new` takes the further entries of its menu as
  `MenuEntry` (`GestureCommand::new(..).into()`), and `MenuAnchor::item` and `MenuSpec::item` take
  either.

### Fixed

- **`flui-widgets`**: a menu item whose action is disabled is dimmed, is told as disabled to
  assistive technology and leaves the menu open when chosen; it looked and closed like any other.
  It follows the action while the menu is open.
- **`flui-widgets`**: the keys of a `MenuAnchor`'s commands perform them while the focus is in the
  anchor's view. They were dropped without a word. A key the platform reserves, or that an earlier
  command of the menu has, is not bound, with a warning.
