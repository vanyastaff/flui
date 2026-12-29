### Changed

- **Breaking, `flui-app`**: `AppConfig::dev_reload` takes a closure that builds the hook: write `.dev_reload(move || ImageReloadHook::new(&manifest))` for `.dev_reload(ImageReloadHook::new(manifest))`. Each event loop builds, attaches and destroys its own, where two loops of one configuration used to share an instance and the second ran without reload ([ADR-0311](/docs/adr/ADR-0311-development-reload-is-a-hook-the-application-installs.md)).
- **Breaking, `flui-view`, `flui-hot-reload`**: `DevReloadHook`, and `ImageReloadHook` with it, is no longer `Send`: a hook stays on the thread of the loop that built it and may hold an `Rc`. `flui_app::testing::ScriptedReload` stays on its test's thread the same way.
- **`flui-app`**: the factory of `AppConfig::dev_tree_observer` is no longer `Send + Sync`.

### Removed

- **`flui-app`**: `DevReload` (`flui::app::DevReload`), which nothing outside the crate could build or use.
