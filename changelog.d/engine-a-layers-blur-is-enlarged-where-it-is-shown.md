### Changed

- **`flui-engine`**: a layer whose filter ends in a blur of more than 3.2 pixels of sigma is enlarged by the draw that
  shows it, as a backdrop's is, and not by a pass of its own: 24 blurred cards take 97 render passes in place of 121,
  and what is kept of each until it is shown is a quarter of the texels (ADR-0506).
