### Changed

- `flui-layer`: boundaries a scroll places in one parent share its chain to the surface, and an effect
  update no longer reads the boundary's slots to find that no child came or went.

### Fixed

- `flui-layer`: a boundary's stored bounds shrink again when what is inside it draws less. A popup that
  closed no longer adds the area it drew to every later move of the boundaries above it, and a slide
  that came to rest no longer makes such a move repaint the whole window. The parent of a child that drew
  back from a side it alone held, or that sits under a filter or a turn, is folded again over its own
  effects and slots, a long list of slots over runs of 16 of them that it keeps from one fold to the next
  ([ADR-0304](/docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)).
