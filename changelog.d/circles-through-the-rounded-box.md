### Changed

- `flui-engine`: a circle or oval draws through the instance of the rounded box, so circles and rounded boxes in a run take one draw and 12 avatars each under a rounded clip of its own take 1 draw instead of 12.

### Fixed

- `flui-engine`: an oval thinner than a pixel covers its area within 5%, and within 2% where it is long, where one 24 pixels long could be up to 16% too heavy, and a circle of a tiny radius under a large scale keeps its size.
