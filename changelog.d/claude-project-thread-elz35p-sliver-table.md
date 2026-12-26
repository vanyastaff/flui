### Added

- `SliverTable`: a table in a `CustomScrollView` that builds the rows near the window, under a header that stays at the top. A `TrackSize::Intrinsic` column is as wide as the header's cell and the first window of rows need, and keeps its width through a scroll, a filter and a sort. `RowExtent` says how tall the rows are (ADR-0538). A screen reader is told how many rows the table has and which one it reads. `widest` cells are measured with the first window and never shown, and `find_index_by_key` keeps the state of a row that moves to where the page scrolls.
- `SemanticSetMapping::none()`: the children of a lazy sliver form no list or grid of their own, for one inside a table that counts them.

- `PipelineOwner::layout_failed_within`: whether a layout failed in a subtree and has not succeeded since, for a caller that keeps what it reads of a layout.

### Changed

- `LazyMultiBoxRender::set_semantic_set_size(Option<usize>)` is `set_semantic_set(Option<SetSize>)`: a total that is not known is `Some(SetSize::Unknown)`, and `None` declares no set. `SemanticSetMapping::declared_count` is `declared_set`.

### Fixed

- `TableBorder::paint` draws no line between rows in a table that its outer sides fill, where it drew one past them.
