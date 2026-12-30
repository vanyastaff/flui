### Added

- **`flui-native`**: `AppHandler::refused_links`, a method every handler states, says which links of a launch the application does
  not open, `RefusedLinks` holds why, and `HostStart::Refused` tells it to the later process.

### Fixed

- **`flui-app`**: on Linux and Windows a second launch of a single-instance application whose link
  the running one does not open ends with `LaunchError::LinksRefused`, naming the reason, instead of
  `Ok(())` as if the link had opened.
