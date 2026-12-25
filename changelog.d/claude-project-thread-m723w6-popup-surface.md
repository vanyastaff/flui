### Added

- **`flui-interaction`, `flui-runtime`**: `InputSurface::Popup`, the surface on which a popup's page takes
  pointer input, in the page's coordinates, from the frame that commits the page to the one that commits a
  tree without it, which ends what it had open (ADR-0536). `GestureBinding::withdraw_popup` ends a popup's
  input as `withdraw_surface` ends an embedded surface's.
- **`flui-rendering`**: `PipelineOwner::popup_roots` lists the pages of the popups in the tree.

### Changed

- **`flui-protocol`, `flui-testing`**: an input recording names the popup a press was on
  (`RecordedSurface::Popup`, a row's `popup`). The recording format moves to version 7 and refuses version
  6; the agent protocol moves to 0.83, an addition.
