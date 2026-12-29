### Added

- **`flui-protocol`**, **`flui-semantics`**: `audit.screen` has the rule `no_keyboard`: a control a
  pointer operates that takes no focus, unless it publishes the keys that do the same
  (`Semantics::keyboard_shortcut`) or stands in what publishes a menu and the key that opens it. Every
  `Tester` test ends with it; a test that shows such a control on purpose says so with
  `expect_finding`.
- **`flui-widgets`**: Control+Enter opens the context menu on macOS and iOS; macOS 15 opens one with
  the same keys.
- **`flui-cupertino`**: Tab reaches the items of a `CupertinoTabBar` with `on_tap`, and Enter or Space
  selects one.

### Changed

- **`flui-widgets`**: a dismissible modal barrier, an `InteractiveViewer` and the toolbar of a text
  selection name their keys in the semantics tree.
- **`flui-widgets`**: a `GestureCommand` cannot take the key that opens the context menu; one that
  asks for it is not bound, with a warning, as for the other reserved keys.

### Fixed

- **`flui-widgets`**: an `InteractiveViewer` that may not scale offers assistive technology no zoom.
- **`flui-semantics`**: the slider that stands for the position of a list that loops is judged by no
  rule of `audit.screen`, as that of any other scroll view.
