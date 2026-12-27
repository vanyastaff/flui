### Added

- **`flui-macros`, `flui-widgets`**: `#[derive(Routable)]` trailing `:..catchall` multi-segment parameters, declarative `#[redirect("...")]` aliases, `#[route(..., root)]` stack roots, and in-place `#[query]` updates without remounting pages.
- **`flui-widgets`**: Typed `RouteLink<R>` widget (with `LinkMode`, `SemanticsRole::Link`, and keyboard activation), multi-instance `NavigationBlocker<R>` (`BlockerCause`, `BlockerContext`, `BlockerDecision`, `RouterError::Blocked`), reactive `RouterHandle::watch`, and `AdaptiveRouterScene<R>` (`Scene`, `SceneStrategy`, `SinglePaneStrategy`, `ListDetailStrategy`).
- **`flui-widgets`, `flui-material`, `flui-cupertino`**: `InheritedThemeCapture` and `CapturedThemes` so popups opened through `PageHandle::push_popup` inherit local Material and Cupertino theme overrides while live root theme changes still reach open popups, plus `PageHandle::{push_popup_with_handle, dismiss, dismiss_with}`.
