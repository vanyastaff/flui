### Added

- **`flui-runtime`**: `UiRuntime::popup_surface`, the surface a popup's page takes pointer input on, in the
  page's coordinates: the runtime binds it with the frame that commits the page and releases it, ending
  what it had open, with the frame that commits a tree without it (ADR-0536).
  `UiRuntime::recorded_surface` finds a surface a recording names, a popup's included.
- **`flui-rendering`**: `PipelineOwner::popup_roots` lists the pages of the popups in the tree.
- **`flui-testing`**: `HeadlessHost::popup_surface`, for a press on a popup.
