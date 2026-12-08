### Added

- `AnchoredPlacement`, `PlacementSide`, `PlacementAlignment`, `NoFit`, `Placed`, `PlacementMemory`, `PlacementArea` and the layout delegate `AnchoredLayout` in `flui-widgets`: one policy that places a floating child against its anchor on the first listed side with room, keeps the side it is on while it still fits, shifts it inside the area, mirrors start and end right-to-left, and either limits the child to its roomiest side (`NoFit::Shrink`) or lets it cover its anchor and says so (`NoFit::Overlap`).

### Changed

- The plain popup menu and the selection toolbar place through `AnchoredLayout`: both keep clear of the keyboard and the safe area (`PlacementArea::of`), a menu with room on neither side goes on the side with more room, and the toolbar centres over the middle of the selection rather than its start.
