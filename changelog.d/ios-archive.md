### Added

- **`flui-cli`**: `flui build ios --ipa` writes the archive App Store Connect and TestFlight take,
  with no Xcode project, and says when the signature is one no store takes.
- **`flui-cli`**: `[app] icon` in `flui.toml` names the application's icon, one opaque 1024x1024 PNG,
  which an iOS bundle carries in an asset catalog.
- **`flui-cli`**: an iOS bundle built for a device states the SDK and the Xcode that made it, which
  App Store Connect checks.
