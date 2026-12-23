### Added

- **`flui-system`**: `OsCapability` answers on Linux: the distribution's name and version from `os-release`, the host's inside a Flatpak, and the processor the kernel runs on.

### Changed

- **`flui-system`**: `OsInfo::version` is an `Option`: a system that states no version, such as Arch Linux or a preview of Android, answers `None` instead of `0.0.0`.
