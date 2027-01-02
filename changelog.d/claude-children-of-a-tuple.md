### Added

- **`flui-view`**: a place of a tuple of children holds an `Option`, a `Vec` or an array as well as a
  view: `Column::new((header, error.map(Banner::new), rows, footer))`. `TuplePart` names what fits
  ([ADR-0650](/docs/adr/ADR-0650-a-keyless-child-of-a-tuple-is-told-by-the-place-it-stands-in.md)).
- **`flui-view`**: `BoxedView::in_place_of`, for a parent that wraps each of its children in a view of its
  own: the wrapper takes the place of the child, and the child keeps its state.

### Changed

- **`flui-widgets`**, **`flui`**: the prelude also has `TextStyle`, `FontWeight`, `TextAlign`,
  `TextOverflow`, `TextDirection`, `BoxDecoration`, `BorderRadius`, `ValueKey`, `FieldLines`,
  `AnimatedContainer`, `AnimatedOpacity` and `AnimatedSwitcher`, and with Material `InputDecoration`.
- **`flui-foundation`**: `signal.get(ctx)` in a callback is refused with the form that reads there,
  `signal.peek(ctx, ..)`.
- **`flui-view`**: `Child::get` replaces `Child::as_ref` and gives the child by value, sharing it.

### Fixed

- **`flui-view`**: a keyless child of a tuple keeps its state when the children on both sides of it
  change their type in one build.
- **`flui-material`**: the title of a `ListTile` or an `AppBar` keeps its state when what stands on both
  sides of it comes or goes in one build.
