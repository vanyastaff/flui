### Added

- `DefaultTextStyle::merge` gives the texts below it the style around it with another merged over it,
  and keeps the alignment, the line cap and the overflow, as Flutter's constructor of that name does.

### Changed

- `TextField` and `InputDecorator` read the colour of their label at paint: a pointer over a field in
  error recolours the label and builds nothing.
