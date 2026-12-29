### Fixed

- **`flui-interaction`**: `FocusManager` directional navigation, `current == None` linear traversal, traversal groups, and `settle_orphaned_focus` now re-validate transitions, attachment state, scope boundaries, and candidate eligibility after policy and geometry callbacks.
- **`flui-interaction`**: `DragCursor` now preserves its cursor override across reentrant cursor callbacks and panics, `DragOwner` ignores sibling-window hover and resting-offer checks for already-dropped OS offers, and `DragOwner::stop` cancels active sessions and incoming offers on unattached presentations.
- **`flui-interaction`**: `GestureBinding` now suppresses `PointerEvent::ButtonChange` on refused-tail contacts, and `HitTestSnapshot` retires per-entry `HitMetadata` payloads individually under `FirstPanic` containment on drop.
