### Added

- `TapRegion` and `TapRegionScope` in `flui::widgets`: a region hears, for each pointer contact of its window, whether the contact's down was inside or outside it, classified by the gesture binding against the hit path of that down. Its events (`TapRegionEvent`: `Down`, then one `Up` or `Cancel`, and `Tap` after an `Up` that stayed within its slop and that no other member held on its down) carry the contact's id and the buttons of its down; `group` joins regions into one answer, `TapRegion::maybe_group_of` reads the group of the region above, and `consume_outside` keeps an outside tap from the detectors under it while a drag or a scroll that starts outside still runs. A region the window does not show, or one a `TapRegionScope` drawn over it hides, hears nothing.
- `TapRegionEvent`, `TapContactId`, `TapPhase`, `TapOrigin`, `TapSide` and `TapRegionGroup` in `flui::interaction` and `flui_sdk::interaction`; `TapRegionRegistry`, `TapRegionCell` and `DownHit` in `flui-interaction`, the registry reached by a state through `LifecycleContext::tap_regions`.
- `RenderTapRegion` and `RenderTapRegionScope` in `flui-objects`.
- `PipelineOwner::shows` and `PipelineOwner::painted_before` in `flui-rendering`, read-only questions about the last frame.

### Changed

- A modal popup route's barrier and page sit in a `TapRegionScope`, so a press in a dialog reaches no tap region beneath it.
- `GestureBinding::dispatch_pointer_on`'s hit-test closure in `flui-interaction` returns any `Into<DownHit>`: a `HitTestResult` still converts, and a `DownHit` says that a down was not answered or that a panic cut its path.
- `BuildOwner::with_focus_manager` and `WidgetsBinding::with_focus_manager` take the binding's `TapRegionRegistry` beside the focus manager.
