### Fixed

- A change on a `Transform3d` with a camera, and the card's own turn, repaint the box the camera shows them in; every such frame repainted the whole window. A partial frame skips what a card does not show there, and a `Decal` blur on the card asks for the card's box, not for the window.
