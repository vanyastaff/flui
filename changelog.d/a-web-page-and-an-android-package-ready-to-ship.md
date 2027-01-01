### Added

- **`flui-cli`**: `[app] icon` reaches the web page (the tab, an iPhone's home screen, an installed
  page's manifest) and the APK and app bundle, as an adaptive icon.
- **`flui-cli`**: the page `flui build web` writes shows that it loads, in the device's light or dark
  scheme, and says why when the application cannot start. Its scripts hear `flui-first-frame` and
  `flui-start-failed` on `window`, and a template may hold `{{flui_icons}}`.
- **`flui-app`**: a window given no title carries the name of `flui.toml`, which `flui build` and
  `flui run` compile the application with (`FLUI_APP_NAME`).

### Changed

- **`flui-cli`**: a page asks for its code as it is read, so the download starts half a
  second earlier where a round trip takes 150 ms.
- **`flui-cli`**: `flui platform add web` writes no `manifest.json`: every build makes it from
  `flui.toml`. One a project keeps is used as it is, given the icons where it names none.

### Fixed

- **`flui-native`**: a browser draws no focus ring around the whole canvas at the first key press.
