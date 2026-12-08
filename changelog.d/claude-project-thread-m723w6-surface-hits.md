### Added

- **`flui-runtime`**: `UiRuntime::embed_surface(presentation, root)` mints a surface embedded in a
  presentation's window and binds the render subtree it shows; `UiRuntime::rebind_surface` moves
  it to another root and `UiRuntime::release_surface` unbinds it. Refusals are an
  `EmbedSurfaceError`: an unknown presentation or surface, an exhausted identity mint, and a root
  that is not a live box of the presentation's render tree (`UnknownRoot`, `SliverRoot`) or that
  could not be checked while a frame held the tree (`RenderTreeBusy`). Rebind and release end
  what the surface had open: its held pointer input is dropped, its contacts are cancelled and
  their tail refused, the gesture contests they opened end, a double tap's held one included,
  its latches end, and its hovered regions exit. Pointer input on a surface that shows no
  subtree is refused. `RenderingBinding::hit_test_from` and `PipelineOwner::hit_test_from` walk
  the subtree under a given root in that root's coordinates, and find nothing from a root the
  window does not show (not placed by an ancestor's last layout, left out by an ancestor's last
  paint as an `Offstage` child is, or under a hidden follower); an ancestor's `IgnorePointer`,
  `AbsorbPointer` or clip does not apply to it
  ([ADR-0207](/docs/adr/ADR-0207-host-input-boundary-and-timeline.md) §5).
- **`flui-interaction`**: `GestureBinding::withdraw_surface` ends everything an embedded surface
  has open: contacts, the arena contests their Downs opened (held ones included), touchpad
  swipes, wheel latches, pan-zoom sessions, queued hover moves and the hover of its sources.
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
  whole tree at that position.
- **`flui-runtime`**, **`flui-interaction`**: the hover refresh after a frame re-hit-tests a still
  mouse on an embedded surface too, so a region that moves from under it gets its exit without
  the next motion; it refreshed only the window's devices.
