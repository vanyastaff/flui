### Added

- **`flui-runtime`**: `UiRuntime::embed_surface(presentation, root)` mints a surface embedded in a
  presentation's window and binds the render subtree it shows; `UiRuntime::rebind_surface` moves
  it to another root and `UiRuntime::release_surface` unbinds it. Refusals are an
  `EmbedSurfaceError`. `RenderingBinding::hit_test_from` and `PipelineOwner::hit_test_from` walk
  the subtree under a given root in that root's coordinates
  ([ADR-0207](/docs/adr/ADR-0207-host-input-boundary-and-timeline.md) §5).
- **`flui-testing`**: `HeadlessHost::render_root` names the root of the primary window's render
  tree.

### Changed

- **`flui-interaction`**: the hit test `MouseTracker::update_all_devices` calls receives the
  device's `InputSurface` first: `Fn(InputSurface, Offset<f64>, PointerKind) -> HitTestResult`.
- **`flui-testing`**: `HeadlessHost::embed_surface` takes the root of the subtree the surface
  shows, and its error is `EmbedSurfaceError`.

### Fixed

- **`flui-runtime`**: pointer input on an embedded surface hit-tests the subtree that surface
  shows, at the event's position in that subtree's root coordinates; it hit-tested the window's
  whole tree at that position. A surface with no bound root hits nothing.
- **`flui-runtime`**, **`flui-interaction`**: the hover refresh after a frame re-hit-tests a still
  mouse on an embedded surface too, so a region that moves from under it gets its exit without
  the next motion; it refreshed only the window's devices.
