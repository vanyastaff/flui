### Added

- **`flui-platform`, `flui-runtime`, `flui-view`, `flui-widgets`, `flui-native`**: system Back navigation and route-location reporting across Android, the Web and keyboard Back. A window reports whether its route tree handles Back and which path it shows through `PlatformWindow::system_navigation` (`PlatformSystemNavigation`, `SystemNavigationState`), and receives the shell's Back as `WindowHandler::back_requested` in its FIFO (ADR-0254 §4), which the runtime answers with `UiRuntime::handle_system_back`; `UrlOwner::{handles_back, location}` read the route tree, and `NamedKey::GoBack` is bound to `BackIntent` by `DefaultFocusTraversal`. Android API 33 and later register an `OnBackInvokedCallback` only while the active route tree handles Back (including a root `PopScope` with `can_pop: false`), so the root route keeps Android's predictive back-to-home animation ([ADR-0255](/docs/adr/ADR-0255-mobile-and-web-hosts.md)); `WebWindow` mirrors `Router` paths into `window.history` with a single-entry sentinel and answers `popstate` ([ADR-0330](/docs/adr/ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md)).
- **`flui-native`**: an off-owner Win32 desktop covering tracker in Per-Monitor V2 physical pixels: Windows reports `WindowCapabilities::reports_occlusion` as `Emulated` and `OccludedSurface::Kept`, with timed owed-frame requests ([ADR-0357](/docs/adr/ADR-0357-a-window-says-whether-it-reports-a-covering-and-a-surface-that-shows-nothing-backs-off-on-one-schedule.md), [ADR-0389](/docs/adr/ADR-0389-the-frame-a-covered-window-owes-its-surface-is-asked-of-that-window.md)).

### Changed

- **`flui-native`**: `FluiHost.PROTOCOL` is 11: the dex adds `FluiCallback`, so an APK packed with an older `classes.dex` is refused at start.

### Fixed

- **`flui-native`, `flui-app`, `flui-runtime`**: `WebLoop` arms cancelable page timers for `AppHandler::wake_deadline` while its animation-frame loop stands idle, and `PresentationState::rearm_completion` waits out the dropped-frame backoff instead of spinning on every owner turn ([ADR-0334](/docs/adr/ADR-0334-a-failed-frame-is-painted-again-after-the-dropped-frame-backoff.md)).
- **`flui-app`**: a window that becomes unseen has its raster slot hidden and the executor turned at once, so the GPU context releases its transient pools without waiting for a frame the hidden window never asks for.
