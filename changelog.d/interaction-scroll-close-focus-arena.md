### Fixed

- **`flui-interaction`**: Trackpad scroll arbitration with multiple eligible scroll targets now preserves scroll victory when one scroll proxy wins while another is rejected, and avoids replaying scroll packets when all proxies are refused admission on `Down`.
- **`flui-interaction`**: `GestureBinding` now defers terminal arena settlement (pointer `Up`, capture-loss cancellation, and touchpad swipe `End`/`Cancelled`) to binding retirement when closed mid-dispatch so closed bindings never fire `accept_gesture`.
- **`flui-interaction`**: `FocusManager` now fulfills resumed `FocusScopeNode` first-focus waits when the transition commits in the drain loop, and runs unchanged-traversal keyboard-modality notifications inside the active focus round within the reentrant drain budget.
- **`flui-interaction`**: `GestureArena` now prunes departed members from active holders and ignores `GestureArenaEntry::hold()` calls from non-members so rejected or evicted recognizers cannot deadlock sweeps.
