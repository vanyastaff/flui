### Added

- `flui::view::dev_reload` (`DevReloadHook`, `ReloadEvent`, `ReloadWake`): the development-reload seam (ADR-0311). The host attaches an installed hook once per event loop, polls it at every realm's frame boundary and applies a patch once to every realm; a hook that panics is dropped and the app keeps running.
- `AppConfig::with_dev_reload` and the `dev_reload` field, which install a hook on the application's configuration.
- `flui_hot_reload::ImageReloadHook` (application images) and `flui_hot_reload::ScenePluginHook` (Android `flui run --scene` frames), the hooks a host installs, behind `flui-hot-reload`'s new `host-hook` feature (the facade's `hot-reload` feature turns it on). A scene plugin crate on `flui-hot-reload`'s default features does not build the widget catalog.

### Changed

- The facade's `hot-reload` feature no longer changes `flui-app`; it only re-exports `flui-hot-reload` as `flui::hot_reload`. `flui-app` names no reload crate under any feature.
- An Android app that wants `flui run --scene` frames installs `ScenePluginHook` (`ScenePluginHook::device_library_path` gives the path the CLI pushes to); the runner no longer loads `libflui_scene.so` on its own.
- The Android runner warns when a scene plugin is on the device and no hook is installed.

### Removed

- `flui-app`'s `hot-reload` feature and its optional dependency on `flui-hot-reload`.
- `AppConfig::worker_plugin_path` and `AppConfig::with_worker_plugin_path`. An application's code reloads as images: add `flui-hot-reload` and run `flui run` (ADR-0394).
