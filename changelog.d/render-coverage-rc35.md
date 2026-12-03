### Added

- `Wrap::max_runs` and `Wrap::overflow_indicator` in `flui-widgets`, and `RenderWrap::with_max_runs`,
  `set_max_runs`, `with_indicator`, `with_indicator_count`, `set_indicator_count`, `with_split`
  with `WrapSplit` in `flui-objects`: a wrap lays out at most that many runs and hides the
  children after the last, which stay mounted and are neither painted, hit nor published. With
  an indicator, built with the number of hidden children, the last run gives up the children
  the indicator needs room for, by the rule of the toolbar's collapsed row, and the indicator
  ends it; with nothing left over it is hidden. The count reaches the indicator in the frame
  after the layout that changed it, and a layout that changes neither the shown nor the hidden
  count rebuilds nothing. The room held for a relabelled indicator only widens while the
  constraints, the direction, the spacing, `max_runs`, the number of children and the sizes of
  the children the runs read stay the same, so a label whose width follows the count settles;
  told the count it built the indicator with, the wrap holds the widest of the indicator now
  and the sizes last measured for the other counts, so a replaced indicator gives up the old
  one's room as each count is measured again, and one that resizes at one count settles. A
  wrap with an indicator keeps its hidden children out of focus and stops
  their tickers; one without stays stateless and does not.

### Changed

- `Wrap` takes a second type parameter, the indicator, `()` by default; `Wrap::overflow_indicator`
  returns a `Wrap<C, OverflowIndicator>`, which is a stateful view whose state is
  `WrapSplitState`.
- `RenderWrap` paints, hit-tests and publishes nothing after a layout that failed or whose size
  the walk refused, until a layout succeeds; it painted every child at the offsets the failed
  layout left.
- `RenderWrap` lays its children out in child order, except that the overflow indicator, its
  last child, is laid out right after the first child past the last run kept.
- `RenderWrap` and `Wrap` take a negative or non-finite spacing or run spacing as 0, as
  `RenderOverflowBar` does for its gaps: a non-finite one published non-finite offsets, and a
  negative one laid children outside the extent the wrap measures its overflow by.
