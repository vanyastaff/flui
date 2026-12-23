### Changed

- `flui-layer`: a scene patch costs less in a long list. Boundaries a scroll places in one parent share
  its chain to the surface; an effect update attaches and detaches no child, where it unlinked and
  linked every one; and a boundary that repaints has its parent take that change alone while a slot
  next to it, or the parent's bound, reaches as far as it did.

### Fixed

- `flui-layer`: a boundary's stored bounds shrink again when what is inside it draws less. A popup that
  closed no longer adds the area it drew to every later move of the boundaries above it, and a spring
  that settled no longer makes such a move repaint the whole window
  ([ADR-0304](/docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)).
