### Fixed

- `RenderSliverFloatingExtentHeader::apply_snap_command` now defers settle snap decisions to the next `perform_layout` pass via `FloatingHeaderState::owe_settle` and returns `RenderUpdateImpact::LAYOUT` (propagated through `PersistentHeaderRenderObject::deliver_snap`), so a snap starts from the post-scroll effective offset instead of jumping back to the prior layout.
