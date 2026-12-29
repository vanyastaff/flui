### Fixed

- **`flui-engine`**: a cut-out image on a `Card3d` or in a `PbrMaterial`'s base colour no longer shows
  the colour of its transparent texels along its edge.

### Changed

- **`flui-engine`**: an image drawn on a 3D card or as a material's base colour, and by an image shader at
  `FilterQuality::Medium` or `High`, is held in one texture where it took two.
