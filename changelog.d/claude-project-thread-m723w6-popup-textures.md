### Added

- **`flui-layer`**: `SceneVersion::popup_draws` says whether the page of a popup draws one of the
  given textures, so a new image of it draws that page again (ADR-0536).
- **`flui-engine`**: `SlotConfig::textures_of` has a slot draw the external textures sent to
  another, those that wait there with a frame not drawn yet included.

### Fixed

- **`flui-app`**: a video, a camera or another external texture on a menu that goes past its
  window's edge is shown there and follows its new images. It was left out of the menu before.
