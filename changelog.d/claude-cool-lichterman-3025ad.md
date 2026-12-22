### Changed

- Text laid out at another width is broken into lines and painted again only where the width moves a line. A window resized a pixel at a time lays out a wrapped message in about a quarter of the time it took, and a drag that moves its lines at every step costs what it did.
- `ShapedParagraph::size` is the box of the paragraph's lines: left-aligned text laid out in a wider box reports the width of its widest line there and no longer the box's. `TextPainter::size` still reports the box.
