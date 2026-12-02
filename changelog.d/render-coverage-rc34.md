### Added

- `FirstThatFits` in `flui-widgets` and `RenderFirstThatFits` with `FitAxes` in `flui-objects`:
  of its children, alternatives in order of preference, the first whose size with the maximum
  lifted on the chosen axes (both by default) is within the maximum it is given is shown at that
  size; when none is, the last is shown under the constraints as given. Each alternative is laid
  out at most once per layout, the last is never measured unbounded and the alternatives after
  the one shown are not laid out, so a `LayoutBuilder` in an alternative builds once for the
  constraints it sees. The others stay mounted and are neither painted, hit nor published. An
  alternative that fills what it is given belongs last: a probe whose layout fails, or that is
  served from a layout that failed, ends the search on the last alternative. The intrinsic sizes
  are the first alternative's; the dry layout and the dry baseline make the layout's choice
  while no alternative the layout lays out has failed.
