### Added

- **`flui-foundation`**: `CrossThreadCondvar::wait_for` waits with a timeout.

### Changed

- The engine's memory budget starts at what the kind of the device can spare: 512 MiB on a card with
  memory of its own and 128 MiB on a phone or a tablet, where it was 256 MiB everywhere.
  `AppConfig::memory_budget` sets it as before.
