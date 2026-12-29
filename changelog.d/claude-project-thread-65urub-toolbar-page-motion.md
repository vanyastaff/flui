### Added

- flui-widgets: `ToolbarPages` turns its page on a horizontal fling, mirrored right to left, and `ToolbarPages::transition` fades a page out and the next one in while the toolbar runs to its width. A step made within the fade counts, and reduced motion turns the page at once.

### Changed

- flui-cupertino: the selection toolbar's pages turn over Flutter's 125 ms fades instead of at once, on a chevron or a horizontal fling.
