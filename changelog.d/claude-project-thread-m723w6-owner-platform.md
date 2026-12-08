### Added

- **`flui-native`**: `testing::data_transfer` gives the drag transport of a platform a test
  turns by hand, with no run and so no `OwnerPlatform`; `HeadlessPlatform::data_store` (with
  `scripted`) gives the store a headless platform hands its application, before the run.

### Changed

- **`flui-native`**: `OwnerPlatform::on_wake` returns nothing. Every host has owner turns, and a
  callback offered once the loop stopped accepting owner work (after a quit) is dropped,
  contained, and never runs
  ([ADR-0327](/docs/adr/ADR-0327-the-native-host-is-owner-local-and-runs-its-io-on-the-runtime-its-creator-hands-it.md)
  §1).

### Removed

- **`flui-native`**: `Platform::data_transfer`, `Platform::data_store` and
  `Platform::release_session_end`; the owner reaches them as `OwnerPlatform::data_transfer`,
  `data_store` and `release_session_end`
  ([ADR-0327](/docs/adr/ADR-0327-the-native-host-is-owner-local-and-runs-its-io-on-the-runtime-its-creator-hands-it.md)
  §1).
- **`flui-native`**: `WakeRegistrationError`, which only `OwnerPlatform::on_wake` returned.
