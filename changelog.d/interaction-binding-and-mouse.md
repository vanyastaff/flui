### Fixed

- **`flui-interaction`**: `GestureBinding` now cross-cancels touchpad swipes and active pointer contacts sharing a `PointerId` on `Down`, `Cancel`, and `TouchpadSwipe(Start)`, preventing arena collisions.
- **`flui-interaction`**: `MouseTracker` now updates `cursor_owner` when following frozen pointer movement so the cursor updates immediately after hover unfreezes.
- **`flui-interaction`**: `GestureBinding` no longer fires `MouseRegion::on_hover` while hover is frozen.
- **`flui-interaction`**: Scroll-fed contacts now flush resampled pointer input before deciding their release verdict on `ScrollPhase::Ended`, preventing double handling by both `DragGestureRecognizer` and scroll targets.
- **`flui-interaction`**: `PointerEventResampler` now enforces monotonic emitted timestamps across `Cancel`, `Enter`, `Leave`, and `ButtonChange` events.
- **`flui-interaction`**: `GestureBinding` now scopes `InputSequenceId` during `DeviceRemoved` contact cancellation and publishes the contact's sequence during `Cancel(Claimed)` delivery.
