### Added

- **`flui-layer`**: `SceneVersion::popup_changed` names the version that last changed the page of a
  popup, and `SceneVersion::popup_moved` says whether a track moved it, so a popup's surface is
  drawn again for its own page and not for its window's changes (ADR-0536).
