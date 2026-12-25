### Added

- `flui::services::system` gains `StatusIcons` on Windows, macOS and Linux: an icon beside the clock with a text and a menu. `show` answers a `StatusItem`, which keeps the icon while it is held; `update` changes picture, text and menu together, and `next_event` waits for a choice or for the icon to appear or go. `ScriptedSystem` shows icons, opens their menus and chooses in a test ([ADR-0534](/docs/adr/ADR-0534-a-native-menu-is-a-value-and-a-status-icon-is-a-menu-with-a-picture.md)).
- `flui_platform::menu`: `Menu<C>`, a native menu as a value over the application's own commands. A choice is a command, never a string or an index.
- On Windows and Linux an application that hides its last window while it shows a status icon stays within reach: once no icon is shown for three seconds, the window hidden last is shown again.
- A window shown or activated for a choice of a status icon's menu comes to the front on Wayland and X11, with the right the desktop gave for that choice.
- `ProviderContext::way_back` tells the host of a way back to the application's windows, for a capability of another crate that offers one.

### Changed

- A picture with no visible pixel is no longer a black square as an icon on Windows.
