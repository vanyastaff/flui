### Added

- **`flui-platform`, `flui-runtime`, `flui-native`, `flui-widgets`**: Predictive Back gesture progress seam (`BackGestureEvent`, `BackGestureEdge`, `WindowHandler::back_gesture`, `PredictiveBackState`, `HeadlessHost::simulate_back_gesture`) driving the active `TransitionRoute` animation live while respecting `PopScope`, `LocalHistoryEntry`, `NavigationBlocker`, and nested `Outlet` Back descent ([ADR-0547](/docs/adr/ADR-0547-predictive-back-drives-the-active-transition-route-animation-from-platform-gesture-progress.md)).
