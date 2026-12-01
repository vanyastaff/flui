### Added

- `OverflowBar` in `flui-widgets` and `RenderOverflowBar` with `OverflowBarAlignment` in
  `flui-objects`: children in a row while the row, with its `spacing`, fits the width, and
  otherwise a column of the same children with `overflow_spacing`, `overflow_alignment` and
  `overflow_direction`. An `alignment` makes the row as wide as the bar may be, except under an
  unbounded width; the ambient `Directionality` mirrors both forms. The dry layout and the dry
  baseline take the form the layout takes; the intrinsic heights decide it by the children's
  maximum intrinsic widths. The bar's baseline is the highest of its children's where they are
  placed. A negative or non-finite gap is taken as 0. An `Expanded`, a `Flexible` or a `Spacer`
  under it is refused when it is mounted, in every build profile.
