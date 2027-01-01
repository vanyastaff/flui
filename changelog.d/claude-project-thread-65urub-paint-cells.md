### Added

- **`flui-foundation`**: `Hosted<T>`, a value and its listener list in the one `Rc` allocation the
  value is shared through, built by `SharedListenable::new`, so a shared value and its listener list are one
  allocation; a value moved out of its `Rc` admits no listener and drops the ones it holds, and a
  debug build panics on its `listen` or `notify`. The facade exports it from `flui::foundation`
  ([ADR-0423](/docs/adr/ADR-0423-a-controls-state-colours-are-read-at-paint.md) §1, Proposed;
  this is its first step).
- **`flui-painting`**: `PaintValue<T>`, a painted value that is `Fixed` or `Live`, and
  `PaintSource<R, O>`, a `PaintRecord` (a `Copy` tuple record in a `Cell`, beside its owner's
  data) in a `SharedListenable`. `PaintValue::live(source, RecordField::<I>)` reads field `I` of the record at
  paint through the sealed `PaintField`, so no application code runs at paint and the values one
  source paints share one subscription (ADR-0423 §3).
- **`flui-widgets`**: `WidgetStatesController::is_disposing`, whether a control that writes the
  controller is tearing down (a cancelled contact, the last clear of what it wrote), so a
  listener can skip work for a control that is going.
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
  size, the shape, the text style or `Disabled` still rebuilds the button. A button removed while
  pressed runs none of its resolvers as it goes. The label still takes the foreground at build,
  folded into its text style, so a style whose foreground varies by state rebuilds on that change
  (ADR-0423 §4 is not built yet).
