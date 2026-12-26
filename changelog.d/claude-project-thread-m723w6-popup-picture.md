### Added

- **`flui-layer`**: `Scene::of_popup` and `PopupView` draw the page of a popup on a surface of its own;
  `SceneVersion::popup` finds it and `Scene::background` clears that surface to nothing (ADR-0536).
