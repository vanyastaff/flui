### Added

- flui-material: `AppBar::title_spacing` and `SliverAppBar::title_spacing` set the room on each side of the title.

### Changed

- flui-material: the title of an `AppBar` stands 16 px from the bar's edge, the leading slot and the actions, where it touched them.

### Fixed

- flui-widgets: a scrollable far down its content no longer logs "consumed outside what it was offered" for the rounding of its offset, and the rounding is no longer offered to the scrollable around it.
