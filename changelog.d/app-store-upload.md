### Added

- **`flui-cli`**: `flui upload ios` hands an `.ipa` to App Store Connect from any host, with the API
  key `[app_store]` in `flui.toml` names, and reports what App Store Connect says of the build.
- **`flui-cli`**: `flui build macos --notarize` has Apple notarise the signed `.app` and staples the
  ticket to it, so that a downloaded copy opens.
