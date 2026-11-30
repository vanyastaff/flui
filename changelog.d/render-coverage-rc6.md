### Added

- `OverflowBar` in `flui-widgets` and `RenderOverflowBar` with `OverflowBarAlignment` in
  `flui-objects`: children in a row while the row, with its `spacing`, fits the width, and
  otherwise a column of the same children with `overflow_spacing`, `overflow_alignment` and
  `overflow_direction`. An `alignment` makes the row as wide as the bar may be; the ambient
  `Directionality` mirrors both forms. The intrinsics and the dry layout take the form the layout
  takes. An `Expanded`, a `Flexible` or a `Spacer` under it is refused when it is mounted, in
  every build profile.
