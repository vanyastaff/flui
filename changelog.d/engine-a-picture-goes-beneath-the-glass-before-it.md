### Changed

- **`flui-engine`**: a feed of pictures with frosted buttons, tags or captions on them, each in no `BackdropGroup`,
  copies the page once for up to 33 panes, where the page was copied and its pass opened again for each. A pane whose
  blur reaches the next picture still has a copy of its own.
- **`flui-engine`**: the corners of a stroke thinner than a pixel, which is drawn a pixel wide, reach at most two pixels
  past what they would at its own width, whatever its miter limit.
