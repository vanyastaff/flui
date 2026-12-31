### Added

- `Card::filled`, `Card::outlined` and `Card::side`: the other two cards of Material 3.
- An `AppBar` shows a menu button for the drawer of its `Scaffold`, at its start for the drawer and at its end for the end drawer. On a page that can pop it takes the place of the back button. `automatically_imply_actions(false)` of `AppBar` and `SliverAppBar` leaves out the second.
- The `flui` facade holds the look of the Cupertino catalog as golden sheets in the light and the dark theme.

### Changed

- **BREAKING:** `WidgetsLocalizations` asks for `open_navigation_menu_label`, the name of that menu button.

### Fixed

- The title of a disabled `CupertinoButton::filled` is grey: it was white on a light grey fill.
- The line under a `CupertinoNavigationBar` and over a `CupertinoTabBar` is in `CupertinoColors::SEPARATOR`: in the dark theme it was black on a dark bar, and in the light one it is a little lighter than before.
