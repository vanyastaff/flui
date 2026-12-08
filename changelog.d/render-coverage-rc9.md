### Added

- `RenderTreeSliver` in `flui-objects`: a lazy list of a tree's visible rows, each set in across
  the axis by its depth times a `TreeIndentation` (from the right when the cross axis runs right
  to left). It reads the rows from one revision of a roster (`TreeRowDelegate`, `RosterRevision`)
  and splices each edit since the revision it holds into its offset index, so a toggle asks only
  the extents of the rows it adds. `set_reveals` takes up to `MAX_TREE_REVEALS` blocks of rows,
  each with an animation of the fraction it shows: a block slides its rows in and out as one,
  clipped at the row above it, and a row the clip hides takes no tap and is not published. The
  row at the top of the viewport stays in place when rows above it are added, removed, revealed
  or hidden.
- `SliverTree` and `SliverTreeConfig` in `flui-view`, and `TreeSliver` in `flui-widgets`: a sliver
  over a `TreeNodeSource` that asks a node's children only when the node expands, with
  `TreeRowExtent` for the rows' extents, `indentation`, `duration` (150 ms by default) and a
  `TreeSliverController` that expands, collapses and toggles nodes. A row keeps its state when
  rows are inserted or removed above it, and publishes a tree item with its level, its position
  among its siblings and whether it is expanded. A controller drives the first tree that holds
  it: a second tree given it while the first lives logs the refusal and uses a controller of its
  own. A source whose children loop back or never end is shown, each node expanded once and at
  most 2^20 rows, with the refusal logged.
