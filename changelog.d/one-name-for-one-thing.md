### Changed

- **`flui-runtime`**, **`flui-platform`**, **`flui-engine`**, **`flui-devtools`**: four unrelated
  types named `FrameOutcome` say whose outcome they are: `PumpOutcome`, `FrameRequestOutcome`,
  `RasterOutcome` and `PresentationOutcome`. `flui-scheduler` keeps `FrameOutcome`.
- **`flui-rendering`**: the context of a layout body, `Cx`, is `LayoutContext`; the root render
  object, `RenderView`, is `RenderRoot`, so `RenderView` is the trait of `flui-view` alone.
- **`flui-layer`**: `Motion` is `TransformMotion` (also where `flui-rendering` exports it),
  `Effect` is `EffectLayer`, `Bounds` is `ContentExtent`, `RasterBase` is `DamageBaseline` and its
  `shown` is `set_shown`.
- **`flui-platform`**: `LayerSurface` is `CompositionSurface` and `MayGo` is `NavigationDecision`.
- **`flui-app`**: the receipt of `open_window`, `WindowRequest`, is `MainWindowReceipt`.
- **`flui-interaction`**: `handle_pointer_event_with_result` is `handle_hit_tested_pointer_event`.
- **`flui-scheduler`**: `handle_app_lifecycle_state_change` is `handle_app_lifecycle_state_changed`,
  as in `flui-view`.

### Removed

- **`flui-view`**: `RootElement` and `RootElementImpl`, which nothing mounted.
- **`flui-painting`**: `styling::PhysicalShape`, which nothing read; the widget of that name stays.
