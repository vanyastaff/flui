### Fixed

- **`flui-foundation`**: Marked `FirstPanic` as `#[must_use]` and added `FirstPanic::scope` so collected panics cannot be silently dropped.
- **`flui-runtime`**: Replayed remaining `held_pointer_input` on `Idle` frames (and kept `has_pending_input_work()` true while held replay is due) so a contained panic or reentrant pointer event during initial commit replay cannot permanently deadlock pointer input.
- **`flui-runtime`**: Contained wake and redraw calls under `FirstPanic` in `replay_committed_held_pointer_input`, `install_captured_text_sizing_for`, `withdraw_captured_text_sizing_for`, `end_surface_input`, and `note_primary_device_recovery` so wake failures never replace primary panics or leave the IME commit gate closed.
- **`flui-runtime`**: Added `url_owner.pop_back()` fallback for unhandled `PointerButton::BACK` presses in `route_pointer_event_entered`.
- **`flui-runtime`**: Added `OwnerHost::dispatch_input_on` so ended OS drag events (`Dropped`/`Exited`) still reach a closing presentation's `UiRuntime::refuse_drag`.
- **`flui-app`**: Drained reentrant `WindowRoutes` `input`, `state_changed`, `surface_changed`, and `frame_requested` callbacks before returning, routed platform input through `OwnerHost::dispatch_input_on`, and updated `WindowCommandQueues::window_with_id` to check `handle.is_open()` without reading window state under a `RefCell` borrow.
