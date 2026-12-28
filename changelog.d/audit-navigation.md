### Added

- **Typed page results** (`flui-widgets`): `RouterHandle::push_for_result::<T>` pushes a page and
  returns its `RouteResult<T>`, and `RouterHandle::pop_with` pops with a value (ADR-0093 §3). The
  result resolves to `Some(value)`, or to `None` for a page that leaves without one (a pop, a
  replace, a `go` that drops it, its router unmounting).

### Changed

- **`RouteResult<T>` is owner-thread state** (`flui-widgets`): it is an `Rc`/`RefCell` channel and
  no longer `Send`, and route results need no `Send`: the bound is gone from `Route::Output`,
  `PageRoute`, `PopupRoute`, `SimpleRoute`, the `NavigatorHandle` doors that take a result,
  `show_dialog` and `cupertino_page_route`, and neither `Send` nor `Clone` is needed of `T`.

### Fixed

- **Unmounting a navigator no longer strands awaiting tasks** (`flui-widgets`): every result still
  pending resolves to `None` and wakes its task, after the history lock is released; a
  panicking waker or observer leaves the others delivered and is raised once teardown has run.
