### Changed

- **`flui-testing`**: a `window_conformance::WindowFixture` whose window system holds a grab back
  until a pointer comes over the window says so with `grab_waits_for_a_pointer`, and the kit takes
  a window that publishes no grab meanwhile.

### Fixed

- **`flui-cli`**: `flui run --agent --device browser:chrome` draws an application built with the
  `webgl2` feature (`flui create` names it) on a machine without a GPU.
  Chromium refuses software WebGL unless it is asked, so the page stayed blank and the agent read
  no tree.
- **`flui-native`**: in Safari a canvas gets back the `style` attribute it had, or none, when its
  window closes. It kept an empty one.
