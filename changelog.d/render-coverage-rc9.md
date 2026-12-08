### Added

- `RenderTreeSliver` in `flui-objects`: a lazy list of a tree's visible rows, each set in across
  the axis by its depth times a `TreeIndentation` (from the right when the cross axis runs right
  to left). It reads the rows from one revision of a roster (`TreeRowDelegate`, `RosterRevision`)
  and splices each edit since the revision it holds into its offset index, so a toggle whose
  edits the roster's log still reaches asks only the extents of the rows it adds; a revision
  it cannot edit into forgets every extent. `set_reveals` takes up to `MAX_TREE_REVEALS` blocks of rows,
  each with an animation of the fraction it shows: a block slides its rows in and out as one,
  clipped at the row above it, and a row the clip hides takes no tap and is not published. The
  row at the top of the viewport stays in place when rows above it are added, removed, revealed
  or hidden, also in a frame that scrolls, and across a roster that replaces another when
  the new one says where the row went (`TreeRowDelegate::row_of`).
- `SliverTree` and `SliverTreeConfig` in `flui-view`, and `TreeSliver` in `flui-widgets`: a sliver
  over a `TreeNodeSource` that asks a node's children only when the node expands, with
  `TreeRowExtent` for the rows' extents, `indentation`, `duration` (150 ms by default) and a
  `TreeSliverController` that expands, collapses and toggles nodes. A node starts as
  `TreeNodeSource::is_initially_expanded` says when it first gets a row, at mount or under a
  node expanded later, and keeps what a command decided for it. A row keeps its state when
  rows are inserted or removed above it, and publishes a tree item with its level, its position
  among its siblings and whether it is expanded. A controller drives one tree at a time: a
  second tree given it while the first lives waits and takes it over when the first lets go,
  so a tree that replaces another in one build keeps the application's controller. A source
  that lists a node again or whose children never end is shown, each node's children once and
  at most 2^20 rows, with the refusal logged. A row of a block that is revealing or hiding
  takes no focus until the block settles, and under reduced motion a toggle changes the rows
  at once.

### Changed

- `RenderSliverVariedExtentList` measures a change of its answers from the row its own scroll
  offset names, so a change in a frame that also scrolls keeps that row in place; it kept a
  row only when the offset had not moved since the last layout.

### Fixed

- `RenderViewport` and `RenderShrinkWrappingViewport` apply a sliver's scroll offset correction
  in a pass laid out over a failed descendant, and keep the corrections of a pass that fails
  later or whose offset is written meanwhile. They were dropped, so the first visible row of
  a lazy list moved while a sibling's layout failed.
