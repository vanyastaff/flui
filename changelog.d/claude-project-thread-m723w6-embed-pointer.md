### Added

- **`flui-embed`**: `EmbeddedUi::input` says whose a pointer is: `InputHandled::Yes` where something of the
  interface takes it, and for the rest of a contact, a pinch or a swipe that began there; `No` where the application's own
  scene shows.
- **`flui-interaction`**: `GestureBinding::is_scroll_claimed`.
- **`flui-runtime`**: `UiRuntime::takes_pointer_event`, for a host that shows a window over content of its own.
