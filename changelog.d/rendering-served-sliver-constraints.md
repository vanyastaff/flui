### Added

- `flui-rendering`: `SliverLayoutContext::served_child_constraints` reports the constraints under which a layout-poisoned sliver child's served geometry was computed.

### Fixed

- `flui-objects`: `RenderDecoratedSliver` and `RenderSliverClip` build their decoration rectangle and clip shape over a served sliver child's original layout constraints instead of the serving pass's constraints, so decoration and clip stay aligned with the served child's painted content when scrolling.
