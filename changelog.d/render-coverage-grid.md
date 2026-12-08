### Added

- **`flui-widgets`**: `Grid` lays its children out on a grid of column and row tracks, each sized
  by a `TrackSize`, with a gap between tracks on each axis. A child wrapped in a `GridCell` starts
  at the column and row it names and spans as many tracks as it says; the other children take the
  next free cells in row order, and a cell past the declared tracks adds tracks of the grid's
  implicit size. A `Fraction` track is a share of the room the gaps leave, so fractions that sum
  to one fill the grid. Two children whose cells overlap, a cell past `MAX_GRID_TRACKS`, an axis
  whose tracks and gaps sum past the largest finite length and a flex track on an axis the parent
  leaves unbounded are layout errors. Column 0 sits at the start edge of the ambient
  `Directionality`, and reading order is the children's order.
- **`flui-objects`**: `RenderGrid`, `GridParentData` and `MAX_GRID_TRACKS`, the render object and
  parent data under `Grid` and `GridCell`.

### Fixed

- **`flui-objects`**: a `TrackSize` whose `Fixed` length or `Fraction` is negative or NaN, or whose
  flex factor is negative or not finite, is zero, so a `Table` column no longer resolves to a
  negative width and lays its cells out at one.
