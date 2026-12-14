### Added

- **`flui-foundation`**: `HostedNotifier` and `NotifierHost`, a listener list held inline in the
  `Rc` allocation of the value it notifies for, built by `HostedNotifier::host`, so a shared value
  and its listener list are one allocation; the facade exports both from `flui::foundation`
  ([ADR-0423](/docs/adr/ADR-0423-a-controls-state-colours-are-read-at-paint.md) §1, Proposed;
  this is its first step).
- **`flui-painting`**: `PaintValue<T>`, a painted value that is `Fixed` or `Live`; a `LiveValue`
  reads one field of its owner's source at paint through a `PaintField` type, made by
  `PaintValue::live::<F>(source)`, so the values one source paints share one subscription
  (ADR-0423 §3).
- **`flui-objects`**: `RenderPhysicalClip::shadow_elevation`, the elevation a physical model
  paints for a requested one, for an owner that writes a live elevation.

### Changed

- **`flui-objects`**: `RenderPhysicalModel` and `RenderPhysicalShape` take
  `impl Into<PaintValue<_>>` for their color, shadow color and elevation. While the object is
  attached it subscribes each source its live values read once and repaints without a layout when
  the source notifies; a setter given the same field of the same source does nothing. A live
  elevation that is negative or not finite paints as zero. The objects are no longer `Clone`.
- **`flui-material`**: `Material::color` and `Material::elevation` take
  `impl Into<PaintValue<_>>`. The M3 buttons (`ElevatedButton`, `FilledButton`,
  `OutlinedButton`, `TextButton`, `IconButton`) resolve their style when their states change and
  when they build, and write the background and elevation as one record their surface reads at
  paint through one subscription, from one allocation that also holds their default style: a
  hover or a press repaints the surface, allocates nothing on the button's own path and builds
  nothing beyond `InkWell`'s attach and detach of its painter. A state that changes the padding, a
  size, the shape, the text style or `Disabled` still rebuilds the button. The label still takes the
  foreground at build, folded into its text style, so a style whose foreground varies by state
  rebuilds on that change (ADR-0423 §4 is not built yet).
