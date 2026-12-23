### Changed

- `flui-layer`: a patch reads what it changes and not what stands beside it. Boundaries a scroll places
  in one parent share its chain to the surface, an effect update reads no slot, and a boundary that
  repaints inside a wide parent leaves the parent's other slots unread.

### Fixed

- `flui-layer`: a boundary's stored bounds shrink again when what is inside it draws less. A popup that
  closed no longer adds the area it drew to every later move of the boundaries above it, and a spring
  that settled no longer makes such a move repaint the whole window
  ([ADR-0304](/docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)).
