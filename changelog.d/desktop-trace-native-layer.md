### Fixed

- **`flui-app`**: on Windows, macOS and Linux, the journal of what the OS delivered lives as long as
  the application's loop. It ended as the platform started, so a `flui-driver` trace of a desktop
  application held no native layer
  ([ADR-0390](/docs/adr/ADR-0390-a-page-journals-its-native-layer-as-a-native-host-does.md)).
