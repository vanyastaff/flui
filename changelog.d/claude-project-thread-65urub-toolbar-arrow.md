### Added

- flui-widgets: `MenuStyle::hover_label` colours the label of the item under the mouse, `MenuStyle::backdrop` filters what lies behind a menu within its corners, and `MenuPopup` is the popup menu of a selection, which a look of its own opens in a `MenuStyle`.

### Changed

- flui-cupertino: a secondary click on a selection opens a menu with the look of macOS on every platform but iOS, Android and Fuchsia: a frosted panel 222 px wide, opaque where it stands past the window's edge, whose item under the mouse takes the theme's primary colour.
- flui-widgets: `MenuStyle::item_height` is the least height of an item, where a taller label overflowed it, and `MenuBarStyle` pads its items by 6 px above and below.

### Fixed

- flui-widgets: `ToolbarPlacement::anchor` of a toolbar under the selection is the bottom of the selection's last line, where it was the foot of the handle under it, 12 px lower.
- flui-cupertino: a selection toolbar that the window's end pushes up over the handle keeps its arrow.
