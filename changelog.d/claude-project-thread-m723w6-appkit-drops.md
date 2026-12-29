### Added

- **`flui-native`**: a macOS window takes what another application drops on it or on its menus: text,
  HTML, files and links as a URI list, images and PDF. A target may copy or link what is dropped;
  AppKit tells the source before the data is read, so a move is never permitted.

### Changed

- **`flui-native`**: on macOS a paste of `text/uri-list` holds every file and link copied in another
  application, each file by its path, where it held the first alone; GIF and PDF are exchanged under the
  system's own types.
