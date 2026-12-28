### Added

- **`flui-platform`, `flui-runtime`, `flui-testing`, `flui-native`, `flui-widgets`**: Predictive Back gesture progress seam (`BackGestureEvent`, `BackGestureEdge`, `UiRuntime::handle_back_gesture`, `HeadlessHost::simulate_back_gesture`, `RecordingWindowHandler::react_to_back_gesture`) driving the active `TransitionRoute` animation live while respecting `PopScope`, `LocalHistoryEntry`, `NavigationBlocker`, and nested `Outlet` Back descent ([ADR-0547](/docs/adr/ADR-0547-predictive-back-drives-the-active-transition-route-animation-from-platform-gesture-progress.md)).

### Changed

- **`flui-platform`**: `WindowHandler` adds the required `back_gesture(&self, event: BackGestureEvent)` method.
