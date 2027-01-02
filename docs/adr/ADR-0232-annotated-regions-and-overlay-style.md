# ADR-0232: Annotated regions and the coalesced system overlay style

- **Status:** Accepted (2026-10-17)
- **Date:** 2026-10-17
- **Revised:** 2027-01-01: Verification names `crates/flui-layer/tests/annotations.rs` directly; 2027-01-01: the tests are named by the module that holds them.
- **Superseded-by:** [ADR-0567](ADR-0567-a-page-asks-for-the-phones-screen-while-it-is-shown-and-fullscreen-is-one-word-everywhere.md) §4, for the one edge
  the style is read at: each system bar has the style of its own edge
- **Supersedes:** [ADR-0031](ADR-0031-platform-haptics-capability-and-system-chrome-deferral.md) §5, for the
  system-bar overlay style only; the change callback stays deferred

## Context

`AnnotatedRegionLayer` attached a type-erased value to a rectangle, but nothing
produced it from the render tree and nothing read it. ADR-0031 §5 deferred all of
system chrome and recorded what a port of the overlay style needs: a framework
coalescer with pending/latest deduplication and a cache cleared on detach, fed per
frame by annotated regions rather than by direct calls.

## Decision

**Lookup.** `SceneVersion::find_annotation::<T>(point)` returns the topmost `T` at a point of
the retained scene (ADR-0304), read off the version in place; behind `flui-layer`'s `testing`
feature, the oracle it is compared against, a hand-built tree answers
`LayerTree::find_annotations::<T>(point)` with every `T` at a scene
point, topmost first: later siblings and a region's own children before the region.
The point maps through offset-carrying layers, transforms and resolved follower
offsets. A transform unprojects the point onto its subtree's plane as hit testing
does; a singular transform, or one placing that intersection behind the camera,
hides its subtree; a clip whose shape excludes the point hides
its subtree, and `Clip::None` clips nothing. `LayerTree::find_annotation` takes the first.

**Producer.** `RenderAnnotatedRegion` annotates its own box around its child through
a paint scope; `AnnotatedRegion<T>` is the widget, comparing values so an equal
value on rebuild does not repaint.

**Overlay style.** `flui-platform` owns `SystemUiOverlayStyle` and the
`PlatformSystemChrome` capability (`PlatformWindow::system_chrome`, `None` by
default). After each painted frame a presentation probes the middle of its window's
top edge and stages the topmost style; it delivers it once that frame is on screen
(presented, or unchanged with no damage), and only when it differs from the last
delivery, so refused, deferred and surface-withheld frames announce nothing. A frame without the annotation
gives the bar back to its host, which hears of it once (`None`). `WindowExecutionState::Detached` forgets the last delivery, so the next frame
after reattaching resends. A window without the capability records no delivery, so a
backend that gains it later still receives the current style.

The headless backend records deliveries. Android applies the style on the Java
main thread: `WindowInsetsController.setSystemBarsAppearance` with
`APPEARANCE_LIGHT_STATUS_BARS` on API 30+, the `SYSTEM_UI_FLAG_LIGHT_STATUS_BAR`
visibility flag on API 23–29, nothing below 23 (the icon colour is not
controllable). iOS installs a `FluiViewController` as each attachment's root view
controller; its `preferredStatusBarStyle` reads the requested style
(`LightContent` or `DarkContent`), answers
the icons of the window's colour while it has none, and a new
style calls `setNeedsStatusBarAppearanceUpdate` on the main thread. Desktop and Web
backends return no capability.

While a bar has no style, Android and iOS draw in it the icons that are seen on the colour the window's frames
clear to (ADR-0469 §1), which `MaterialApp` and `CupertinoApp` keep the colour of their theme: dark icons where
black contrasts with it more than white. The clock and Android's buttons are read in a dark application on a
light phone, and an application of one's own says it with `AppConfig::background`.
`AppBar` and `CupertinoNavigationBar` name the style that is seen on their own background, and where that is
translucent on the page's colour of the theme under it; `system_overlay_style` names another. The lookup knows of
no paint, so a drawer over a bar leaves the bar's style in force, as in Flutter.

## Verification

`crates/flui-layer/tests/annotations.rs` pins ordering, offsets and transforms, clips,
singular transforms, perspective behind the camera and type filtering. `harness_annotated_region_is_found_in_the_scene_over_its_box`
pins the producer. The `overlay_style` tests of `ui_runtime::tests`
(flui-runtime) pin one delivery per change, no delivery for a refused frame, and
the resend after detach. Android ran on an API-35 device: a probe app toggling the
annotated style made SystemUI report `APPEARANCE_LIGHT_STATUS_BARS` set for `Dark`
and cleared for `Light`, with screenshots matching. The iOS implementation is
type-checked only.
