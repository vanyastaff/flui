### Added

- `SliverDataTable`: a Material data table among the slivers of a page, with the columns, the theme and the selection of `DataTable`, that builds the rows near the window and keeps its heading in sight (ADR-0538). A filter, a return to its page and a scroll do the same work over 300 rows and over 3 000. A text or a heading too long for its cell ends in an ellipsis. `selection(RowSelection)` says what the heading's checkbox shows, and `on_select_all` answers it.
- `DataRow::key`: the identity of a row in the data, so that a sort or a filter keeps its state.
- `DefaultTextStyle::overflow` and `AnimatedDefaultTextStyle::overflow`: how a `Text` below that names no `TextOverflow` shows what does not fit. The `DefaultTextStyle` of a component below, such as a `Card` or a `ListTile`, unsets it.

### Changed

- Each call of `SliverTable::measured_by` adds a value; a change of any measures the columns again.
