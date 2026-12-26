### Changed

- **`flui-engine`**: the picture of a `Card3d` is rasterised for the part of the card the camera shows, at
  the density it shows it, so its text stays sharp on a card near the camera or turned toward it, and a card
  outside the view costs nothing
  ([ADR-0543](/docs/adr/ADR-0543-a-3d-cards-picture-is-rasterised-for-the-part-the-camera-shows-at-the-density-it-shows-it.md)).

### Fixed

- **`flui-engine`**: a `Card3d` of a display list shows its whole picture on a display of any scale; at a
  scale of 2 the picture filled a quarter of its card. A material's live picture past the largest texture
  is fitted to it in place of losing what lay past the limit.
