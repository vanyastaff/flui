### Changed

- **`flui-platform`**, **`flui-semantics`**, **`flui-native`**: `PlatformTextInput`, `PlatformHaptics`, `PlatformSystemChrome`, `PlatformDragSource`, `DragTransport` and `PlatformAccessibility` no longer carry `Send + Sync`, `PlatformWindow` and `HostWindow` hand out `Rc<dyn ...>` capability handles on the owner thread, `HeadlessHostEvents` is owner-local (`!Send + !Sync`), and a deferred `OpenedWindow` resolves its live handle on its owning platform through `OwnerPlatform::opened_window` ([ADR-0323](/docs/adr/ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md), [ADR-0327](/docs/adr/ADR-0327-the-native-host-is-owner-local-and-runs-its-io-on-the-runtime-its-creator-hands-it.md)).
- **`flui-interaction`**: `ResolvedRouteToken` and the route target tickets (`PointerTarget`, `MouseRegionTarget`, `ScrollTarget`, `PanZoomTarget`, `SmartZoomTarget`, `PathClipTarget`, `ShaderMaskTarget`, `LocalPayloadTarget`) are owner-local (`!Send + !Sync`, `!Copy`) with no `ACTIVE_LANES` thread-local stack, and `RouteResolution::token` is a non-`const` method ([ADR-0097](/docs/adr/ADR-0097-no-process-global-state-gate.md), [ADR-0323](/docs/adr/ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)).

### Removed

- **`flui-native`**: `OpenedWindow::window` and `OpenedWindowReach`; call `OwnerPlatform::opened_window` on the owner thread instead ([ADR-0327](/docs/adr/ADR-0327-the-native-host-is-owner-local-and-runs-its-io-on-the-runtime-its-creator-hands-it.md)).
