### Added

- **`flui-platform`**: `WindowHandler::popup_surface_changed`, a required method through which a host
  hands over the surface of a popup (`PopupSurface`) and takes it back before it destroys it. The
  headless host is the only one that calls it so far (ADR-0536).
- **`flui-app`**: the page of a popup is drawn on the surface its window's host gave it, after the
  window's frame and only when the page, its size or its scale changed. A page that was not shown is
  drawn again on a pace of its own. `StandInRenderer::popup_frames_presented` counts its frames in a
  test.
- **`flui-layer`**: `SceneVersion::shows_popups` says whether a scene shows a popup.
