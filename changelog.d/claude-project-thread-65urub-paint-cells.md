### Added

- **`flui-foundation`**: `NotifyingCell<T>`, a `Copy` value shared as an `Rc` between the owner
  that writes it with `set(&self)` and the readers it notifies when the value changes; it is a
  `Listenable`, and the facade exports it as `flui::foundation::NotifyingCell`
  ([ADR-0423](/docs/adr/ADR-0423-a-controls-state-colours-are-read-at-paint.md) §1, Proposed;
  this is its first step).
- **`flui-painting`**: `PaintValue<T>`, a painted value that is `Fixed` or `Live`, read from a
  `NotifyingCell` at paint (ADR-0423 §3).
- **`flui-objects`**: `RenderPhysicalClip::shadow_elevation`, the elevation a physical model
  paints for a requested one, for an owner that writes a live elevation.

### Changed

- **`flui-objects`**: `RenderPhysicalModel` and `RenderPhysicalShape` take
  `impl Into<PaintValue<_>>` for their color, shadow color and elevation. A live value is
  subscribed while the object is attached and repaints it without a layout when its cell
  changes; a setter given the cell it already reads does nothing. A live elevation that is
  negative or not finite paints as zero. The objects are no longer `Clone`.
- **`flui-material`**: `Material::color` and `Material::elevation` take
  `impl Into<PaintValue<_>>`. The M3 buttons (`ElevatedButton`, `FilledButton`,
  `OutlinedButton`, `TextButton`, `IconButton`) resolve their style when their states change and
  when they build, and write the background and elevation into cells their surface reads at
  paint: a hover or a press repaints the surface and builds nothing beyond `InkWell`'s attach and
  detach of its painter. A state that changes the padding, a size, the shape, the text style or
  `Disabled` still rebuilds the button. The label still takes the foreground at build, folded
  into its text style, so a style whose foreground varies by state rebuilds on that change
  (ADR-0423 §4 is not built yet).
