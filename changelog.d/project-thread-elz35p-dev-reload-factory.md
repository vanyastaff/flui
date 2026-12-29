### Changed

- **Breaking, `flui-app`**: `AppConfig::dev_reload` takes a closure that builds the hook: write `.dev_reload(move || ImageReloadHook::new(&manifest))` for `.dev_reload(ImageReloadHook::new(manifest))`. Each event loop builds, attaches and destroys its own, where two loops of one configuration used to share an instance and the second ran without reload ([ADR-0311](/docs/adr/ADR-0311-development-reload-is-a-hook-the-application-installs.md)).
- **`flui-view`**: `DevReloadHook` is no longer `Send`, so a hook may hold an `Rc`.
- **`flui-app`**: the factory of `AppConfig::dev_tree_observer` is no longer `Send + Sync`.

### Removed

- **`flui-app`**: `DevReload`, which nothing outside the crate could build or use.
