### Added

- **`flui-widgets`**: on macOS the menus of a `MenuBar` stand in the application's own bar, joined with
  the standard ones, and the window has no strip. The bar follows the window in front, asks what can be
  chosen as a menu opens, and shows the keys. One the user gives an entry in System Settings works too.
- **`flui-platform`**: `WindowCommand::MenuBar`, the capability `menu_bar`, and
  `WindowHandler::menu_bar` and `is_menu_entry_enabled`, by which a window has menus in the bar of its
  system.
- **`flui-view`**: `WindowHandle::claim_menu_bar`, a window's menus in that bar for as long as the claim
  is held.
- **`flui-testing`**: a headless window with a menu bar of the system: `TestWindow::system_menu_bar`,
  and `TestPlatform` opens it, asks an entry and chooses it.

- **`flui-protocol`**: a native recording says whether its window has menus in the system's bar
  (`menu_bar`); protocol 0.87.

### Changed

- **`flui-widgets`**: an entry of a `MenuBar` whose command nothing performs is off.

### Fixed

- **`flui-interaction`**: a key is tapped (`FocusManager::is_tap`) only where no other key was held as
  it went down, and its tap ends as a handler of its release panics.
- **`flui-testing`**: `HeadlessHost::focus_window` of a closed window leaves the focus where it is.
