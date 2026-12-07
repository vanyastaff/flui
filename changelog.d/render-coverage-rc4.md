### Added

- `DecoratedSliver` in `flui-widgets` paints a `BoxDecoration` behind a sliver, or in front of it
  with `.foreground()`, over everything the sliver can paint: the decoration scrolls with the
  content, covers items a lazy list has not built, and draws its rounded corners, border and
  gradient at the sliver's real start and end. Around a pinned header it follows the header,
  overscrolled or reversed. A shadow that reaches past the scroll view is cut by the scroll
  view's clip while the content overflows it. While a child whose layout failed keeps being
  served its earlier geometry, the decoration is placed by the current scroll offset and can
  part from the content (docs/gaps.md, "A sliver clip or decoration over a served sliver child
  is placed by the serving pass").
- `RenderDecoratedSliver` in `flui-objects`.
