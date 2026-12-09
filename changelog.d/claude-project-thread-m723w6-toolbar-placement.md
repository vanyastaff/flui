### Changed

- flui-widgets: `SelectionMenu::toolbar` takes a `ToolbarPlacementWatch`, which tells the look, from the toolbar's first layout on, the side of the selection the toolbar stands on (`ToolbarSide::Above` or `Below`) and where the selection is from the toolbar (`ToolbarPlacement::anchor`), so a look can draw an arrow toward the selection. A look reads it at paint: the watch is a `Listenable` that notifies when a layout moves the toolbar against the selection.
