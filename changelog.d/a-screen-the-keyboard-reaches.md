### Added

- **`flui-protocol`**, **`flui-semantics`**: `audit.screen` has the rule `no_keyboard`: a control a
  pointer operates that takes no focus, unless it or something above it publishes the keys that do the
  same (`Semantics::keyboard_shortcut`). Every `Tester` test ends with it; a test that shows such a
  control on purpose says so with `expect_finding`.
- **`flui-widgets`**: Control+Enter opens the context menu on macOS and iOS, as macOS 15 does.
- **`flui-cupertino`**: Tab reaches the items of a `CupertinoTabBar`, and Enter or Space selects one.

### Changed

- **`flui-widgets`**: a dismissible modal barrier, an `InteractiveViewer` and the toolbar of a text
  selection publish their keys to assistive technology.
