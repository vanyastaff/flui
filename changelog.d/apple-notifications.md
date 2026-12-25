### Added

- `Notifications` on macOS and iOS, through the notification centre: shown while the application is in front too, their presses and buttons open the application's links, the press that starts the application included. The application runs from the bundle `flui build` makes.
- `TaskbarEntry` on iOS: its count is the number on the application's icon, where the user allows it (`Notifications::ask` asks for it too).
- The first call of a `TaskbarEntry` always reaches the system: `set_count(None)` at the start takes down the count an earlier process left on the icon.
- `CapabilityRegistrar::app_links` hands a plugin the application's own links as it registers (`RunAppLinks`), known once the run started; `CapabilityRegistrar::for_run` makes a registrar for a run.
