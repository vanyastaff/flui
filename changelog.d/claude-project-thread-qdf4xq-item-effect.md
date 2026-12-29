### Added

- `ItemEffect`: how a list or a grid shows an item by its place in the viewport, as a transform about the item's centre and an opacity. `ListView`, `GridView`, `SliverList`, `SliverGrid`, `SliverFixedExtentList` and `SliverVariedExtentList` take one with `.item_effect(..)`. An item is pressed (inside the strip of its sliver) and read out where it is seen, its neighbours and the scroll extent stay, scrolling builds nothing for it, and a stuck header is shown without it (ADR-0544).
