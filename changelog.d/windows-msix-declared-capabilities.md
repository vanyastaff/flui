### Added

- **`flui-cli`**: `[package.metadata.flui.declares]` schema 5 adds `windows.capabilities`,
  `windows.restricted-capabilities` and `windows.device-capabilities`, rendered by
  `flui build windows --msix` into `AppxManifest.xml` `<Capabilities>` in valid AppX XSD order
  alongside `runFullTrust`.
