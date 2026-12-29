### Added

- **`flui-system`**: `QuickActions` lists what the user can start from the application's icon: in the
  jump list on Windows, the Dock menu on macOS, and after a long press on iOS and Android 7.1. Each action
  is a title and a link of the application, which a choice opens in its `Router`, whether it runs or not
  ([ADR-0563](/docs/adr/ADR-0563-a-quick-action-is-a-link-of-the-application-on-its-icon.md)).
- **`flui-platform`**: `DockMenu`, the entries a service adds to the application's Dock menu, and
  `ProviderContext::dock_menu`.

### Changed

- **`flui-platform`**: `AppLinks::admits(&str)` is `AppLinks::admit(&mut str)`, which leaves the scheme and the
  host of an admitted link in lower case.

### Removed

- **`flui-system`**: `jump_list`, `JumpList` and `JumpListTask`. A task that passed arguments is a
  `QuickAction` with a link: `JumpListTask::new("New note").argument("--new")` becomes
  `QuickAction::new("New note", "notes:///new")`.

### Fixed

- **`flui-system`**: on Windows two changes of the jump list made one after the other could end with the
  first. They are made in their order now.
- **`flui-system`**: on Android a press on a notification whose link was written `MyApp:///chat` opened
  nothing, because Android compares schemes as they are written.
- **`flui-native`**: on macOS, where two windows had equal menus, an entry of the bar acted in the window that
  had been in front before.
