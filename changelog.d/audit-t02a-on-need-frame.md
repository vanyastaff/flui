### Changed

- **`WidgetsBinding::set_on_need_frame` takes an owner-local callback** (`flui-view`): the callback
  no longer needs `Send + Sync`, so it may capture an `Rc`. It runs with no borrow of the binding
  held, so it may replace itself.

### Removed

- **`ElementBuildContextBuilder` and `ElementBuildContext::new`** (`flui-view`): read the
  `BuildContext` inside a build, through `flui_view::testing::Recorder`.

### Fixed

- **A frame-request callback that replaced itself hung** (`flui-view`): calling
  `WidgetsBinding::set_on_need_frame` from inside the callback took the lock the call already
  held; the callback now runs with nothing held.
