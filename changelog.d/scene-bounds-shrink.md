### Changed

- `flui-layer`: a scrolled list and a fading subtree cost their scene patch less than half the
  instructions (40 rows placed anew, and an opacity over 500 boundaries): rows placed in one parent
  share its chain to the surface, an effect update leaves the slots alone, and a content's bounds
  are folded in one pass.

### Fixed

- `flui-layer`: a boundary's stored bounds shrink again when what is inside it draws less, so a
  spring that settled or a popup that closed no longer makes every later move of the boundaries
  above it repaint the whole window
  ([ADR-0304](/docs/adr/ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md)).
