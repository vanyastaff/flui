### Added

- **`flui-view`, `flui-app`**: `dev_reload::DevSceneHook` draws a window's frame from a scene plugin in place of the widget tree, installed with `AppConfig::dev_scene`. The application gives a closure that builds the hook, and each event loop builds its own on the thread that runs it, so a hook may hold an `Rc` ([ADR-0311](/docs/adr/ADR-0311-development-reload-is-a-hook-the-application-installs.md)). An application may install a scene hook and a reload hook together, and one that panics leaves the other running.
- **`flui-app`**: a host that never calls an installed development hook says so in the log as it starts: the reload hook on Android, both hooks on the web.

### Changed

- **Breaking, `flui-hot-reload`**: `ScenePluginHook` is a `DevSceneHook`: write `.dev_scene(move || ScenePluginHook::new(&path))` for `.dev_reload(ScenePluginHook::new(path))`.
- **Breaking, `flui-protocol`**: protocol 0.90 names an installed scene hook `dev_scene`, and an app speaking it refuses older clients.

### Removed

- **Breaking, `flui-view`**: `DevReloadHook::scene_frame` and `DevReloadHook::draws_scenes`.
