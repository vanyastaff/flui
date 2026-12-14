### Removed

- **`flui-hot-reload`**: `scene_plugin!` and `app_plugin!` no longer emit `flui_scene_free` or
  `flui_app_free`; `ScenePlugin` resolves `flui_scene_drop` and `flui_app_drop`, bumping the plugin
  ABI token so stale plugin artifacts fail closed with `LoadError::AbiMismatch`.

### Fixed

- **`flui-hot-reload`**: `PluginScene` now borrows the plugin-allocated `Box<Scene>` in place and
  returns it to `flui_scene_drop` / `flui_app_drop` on `Drop` instead of moving `Scene` into the
  host with `ptr::read`, so `Scene`'s internal `SceneVersion` and `BoundaryContent` heap buffers are
  dropped and freed by the plugin image's own allocator, and any panic in a scene payload's `Drop`
  is contained inside the plugin entry rather than aborting across `extern "C"`.
