### Fixed

- An image or a video that is turned, sheared or scaled in motion has smooth sides, in every blend mode and
  under every clip; they were steps of whole pixels unless a path was drawn beside it. Set
  `Paint::anti_alias` to `false` where images are laid side by side under a turn. The sprites of
  `Canvas::draw_atlas` keep hard sides.
- A video cropped to a part of its frame takes no colour from beside the crop.
