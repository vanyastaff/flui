### Changed

- **`flui-animation`**: `Vsync` is `AnimationRegistry`, the registry of running controllers it always was; "vsync"
  now names the display's refresh alone. With it `VsyncRegistration` and `VsyncRegistrationError` are
  `AnimationRegistration` and `AnimationRegistrationError`, and `VsyncUpdate`, `VsyncPublication`, `VsyncDriver` and
  `VsyncRetirement` start with `AnimationRegistry`.
- **`flui-view`**: `VsyncScope` is `AnimationRegistryScope`, and its `vsync()` is `animation_registry()`.
- **`flui-runtime`**, **`flui-testing`**: `UiRuntime::vsync` and `TestPlatform::vsync` are `animation_registry`.
- **`flui-view`**: the element aliases `SliverFixedExtentList` and `SliverVariedExtentList` are `LazyFixedExtentList`
  and `LazyVariedExtentList`, so they no longer share a name with the widgets of `flui-widgets`, which keep theirs.
