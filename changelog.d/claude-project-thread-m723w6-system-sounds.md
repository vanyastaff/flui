### Added

- **`flui-platform`, `flui-system`**: `ctx.capability::<SoundCapability>()` hands out `SystemSounds`, which plays the system's own click, tick or alert where the system has one: the alert on Windows and macOS, the click and the tick on iOS, the click on Android. `RecordedSounds` is its test double, and `ScriptedSystem::with_sounds` puts one behind the handle.

### Changed

- **`flui-widgets`**: a tap on the barrier of a popup or a dialog that is not dismissible plays the system's alert, where the application registers `SystemPlugin` and the system has one.
