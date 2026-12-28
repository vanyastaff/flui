### Added

- **`flui-view`, `flui-platform`, `flui-runtime`, `flui-testing`, `flui-native`, `flui-widgets`**: Multi-entry web browser history (`UrlOwner::stack`, `SystemNavigationState::with_stack`, `UiRuntime::handle_system_location`, `RecordingWindowHandler::react_to_location_request`, `<base href>` subpath and `#/path` hash URL strategies) with `window.navigation.traverseTo` preference and single-entry sentinel reconciliation ([ADR-0546](/docs/adr/ADR-0546-web-history-tracks-the-router-stack-with-multi-entry-navigation-and-falls-back-to-a-single-sentinel.md)).

### Changed

- **`flui-platform`**: `WindowHandler` adds the required `location_requested(&self, location: String)` method, and `SystemNavigationState` adds `pub stack: Vec<String>`.
