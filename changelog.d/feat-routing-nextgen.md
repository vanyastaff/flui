### Added

- **`flui-macros`, `flui-widgets`**: `#[derive(Routable)]` trailing `:..catchall` multi-segment parameters, declarative `#[redirect("...")]` aliases, and `#[route(..., root)]` stack roots ([ADR-0548](/docs/adr/ADR-0548-routable-supports-redirects-catch-alls-roots-in-place-queries-and-navigation-blockers.md)).
- **`flui-widgets`**: Typed `RouteLink<R>` widget (with `LinkMode`, `SemanticsRole::Link`, and keyboard activation), multi-instance `NavigationBlocker<R>` (`BlockedNavigation`, `BlockerCause`, `BlockerDecision`, `RouterError::Blocked`), reactive `RouterHandle::watch`, and `AdaptiveRouterScene<R>` (`Scene`, `SceneStrategy`, `SinglePaneStrategy`, `ListDetailStrategy`).
- **`flui-widgets`, `flui-material`, `flui-cupertino`**: `InheritedThemeCapture`, `CapturedThemes`, and `PageHandle::{push_popup_with_handle, dismiss, dismiss_with}`.

### Changed

- **`flui-widgets`**: `RouterHandle::go` updates kept entries that differ only in `#[query]` fields in place without remounting or running a transition.
- **`flui-widgets`, `flui-material`, `flui-cupertino`**: `PageHandle::push_popup` replays local `InheritedTheme` overrides captured from the `BuildContext` where `PageHandle::of` was called, while themes mounted above the navigator remain live.
