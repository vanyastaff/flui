### Added

- **`flui-layer`**: `SceneVersion::popup_draws` says whether the page of a popup draws one of the
  given textures, so a new image of it draws that page again (ADR-0536).
- **`flui-engine`**: `SlotConfig::textures_of` has a slot draw the external textures sent to
  another, whose frame in the same turn is drawn first.

### Fixed

- **`flui-app`**: a video, a camera or another external texture on a menu that goes past its
  window's edge is shown there and follows its new images. It was left out of the menu before.
- **`flui-native`**: an X11 window that is gone no longer ends the key held in another window of the
  application when the server reports late that the focus left it.
