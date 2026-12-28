### Fixed

- **`flui-material`**: the default insets of `ListTile` and `SnackBar` and the indents of `Divider`
  follow the reading direction. Under RTL a snack bar with an action drew its text against the
  window's edge, and a list tile's 16 and 24 stood on each other's sides. Insets an application
  passes as `EdgeInsets` stay physical.
- **`flui-material`**: `TextFormField` with `InputDecoration { enabled: false }` is disabled, as
  `TextField` is; it took the focus and the input. `TextFormField::enabled` wins over the decoration.
- **`flui-widgets`**: a row of a focusable `TreeSliver` takes the bare arrows alone. Alt+Left, or an
  application's own Ctrl+Right, collapsed or expanded the node instead of reaching the shortcut above.
- **`flui-widgets`**: under a `Form` that validates on its own, a field given a new validator, or whose
  forced error is withdrawn, shows the new verdict in that build. It showed the old one, or no error
  at all, until the next edit.
