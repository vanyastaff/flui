### Changed

- **Owner-thread traits drop `Send + Sync`** (`flui-view`, `flui-foundation`): `Notification` and
  `ViewKey` (with `ValueKey<T>`) no longer require `Send + Sync`. Notifications dispatch and keys
  reconcile on the owner thread, so a payload or key may now hold an `Rc`.
- **Build-during-layout cells are owner-local** (`flui-objects`, `flui-view`):
  `LayoutConstraintsCell` and `HeaderShrinkCell` keep their state in a `Cell` and are shared as
  `Rc` (`RenderLayoutBuilder::new`, `set_shrink_cell`), so `perform_layout` publishes without a
  lock; `BuildDuringLayoutCell` no longer requires `Send + Sync`.

### Fixed

- **Headless frame requests ran on the requesting thread** (`flui-native`):
  `HeadlessHostWindow::request_redraw` called from another thread now queues the frame callback for the
  owner's next turn, coalesced, instead of running owner code on the caller's thread.
