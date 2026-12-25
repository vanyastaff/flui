### Added

- `SliverTable`: a table in a `CustomScrollView` that builds the rows near the window, under a header that stays at the top. A `TrackSize::Intrinsic` column is as wide as the header's cell and the first window of rows need, and keeps its width through a scroll, a filter and a sort. `RowExtent` says how tall the rows are (ADR-0538).
