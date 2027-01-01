### Added

- **`flui-platform`**: `SurfaceTarget::layers`, `SurfaceLayers` and `CompositionSurface`, with which a host
  composes its window of layers and a renderer makes each swap chain on a layer of its own
  ([ADR-0500](/docs/adr/ADR-0500-a-window-shows-a-swap-chain-once-it-holds-a-frame.md)).

### Fixed

- **`flui-engine`, `flui-native`**: a DX12 window on Windows no longer flashes white while it is
  resized. The window shows its last frame until one of the new size is drawn, and most steps of a drag
  make no new swap chain. Each step of a drag ends with its frame on the screen, so the content keeps up
  with the window's edge.
