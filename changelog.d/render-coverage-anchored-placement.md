### Added

- `flui_platform::popup` with `PopupPlacement`, `PlacementSide`, `PlacementAlignment`, `NoFit` and `PlacedPopup`, which `flui-widgets` re-exports beside `PlacementMemory`, `PlacementArea` and the layout delegate `AnchoredLayout`: one policy that places a floating child against its anchor on the first listed side with room, keeps the side it is on while it still fits until an earlier listed side has room to spare, shifts it inside the area, mirrors start and end right-to-left, and either limits the child to its roomiest side (`NoFit::Shrink`) or lets it cover its anchor and says so (`NoFit::Overlap`).

### Changed

- The plain popup menu and the selection toolbar place through `AnchoredLayout`: both keep clear of the keyboard and the safe area (`PlacementArea::of`), and with room on neither side go on the side with more room at their full size. The toolbar centres between the x of the selection's two ends rather than on its start, and a toolbar pushed under the selection goes back over it once there is room to spare above, where before it went back as soon as it fitted; a menu pushed over its anchor likewise stays there until under it has room to spare.
