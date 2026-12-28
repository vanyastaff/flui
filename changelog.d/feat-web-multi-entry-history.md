### Added

- **`flui-platform`, `flui-runtime`, `flui-native`, `flui-widgets`**: Multi-entry web browser history (`MultiEntryHistory`, `WebUrlStrategy` for `<base href>` subpath and `#/path` hash routing, `SystemNavigationState::stack`, `WindowHandler::location_requested`) with `window.navigation.traverseTo` preference and single-entry fallback for apps without a `Router` ([ADR-0546](/docs/adr/ADR-0546-web-history-tracks-the-router-stack-with-multi-entry-navigation-and-falls-back-to-a-single-sentinel.md)).
