### Added

- `DecoratedSliver` in `flui-widgets` paints a `BoxDecoration` behind a sliver, or in front of it
  with `.foreground()`, over everything the sliver can paint: the decoration scrolls with the
  content, covers items a lazy list has not built, and draws its rounded corners, border and
  gradient at the sliver's real start and end. Around a pinned header it follows the header,
  overscrolled or reversed. A shadow that reaches past the scroll view is cut by the scroll
  view's clip while the content overflows it.
- `RenderDecoratedSliver` in `flui-objects`.

### Fixed

- A sliver clip over a child whose layout failed, served the geometry the child last committed
  at another scroll offset, clips where the child paints instead of where the serving pass would
  place the content.
