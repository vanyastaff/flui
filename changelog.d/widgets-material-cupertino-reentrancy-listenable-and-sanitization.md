### Fixed

- Dropped the `RefCell<TextEditingController>` borrow before mutating and notifying listeners in `EditableText` pointer handlers to prevent re-entrancy `BorrowMutError` panics, and skipped cloning the full text buffer when `obscuring` is `None`.
- Read live `shared.has_autoplay.get()` instead of the stale `init_state` flag in `CarouselState` focus and lifecycle listeners, and cloned `CarouselController` before calling `set_paused(true)` to prevent re-entrancy `BorrowMutError` panics.
- Sanitized non-finite and negative geometry values in `FlexibleSpaceBar`, `Divider`, `VerticalDivider`, `AppBar`, `NavigationBar`, `CupertinoTabBar`, and `NavigationToolbar`.

### Changed

- Restricted `MaterialTextFieldState` edit-listener rebuilds to `TextEditingController::is_empty()` transitions instead of every keystroke or caret movement.
- Stored `EditableTextState::rebuild_notifier` behind an `Rc` so `AnimatedBuilder` preserves `Rc::ptr_eq` identity across builds without subscription churn.
- Skipped `SelectionModel::joined` string allocation in `SelectionModel::commit` when `on_selection_changed` is `None`.
- Avoided cloning row callbacks in `DataTable::build` when `on_select_all` is set, preallocated `table_rows`, hoisted `Localizations` lookup out of the row loop, and replaced the per-frame `Vec` in `LinearProgressIndicator`'s `BarPainter::paint` with a stack buffer.
