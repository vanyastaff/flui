### Changed

- Text dragged with the window's edge is painted again when its lines move, and, where the box places them (centred, right-aligned, justified, right-to-left), at each width: left-aligned text of a left-to-right paragraph keeps its painting in between. Text cut by an ellipsis is shaped again.
- `ShapedParagraph::size` of such left-aligned text is the box of its lines: laid out in a wider box, it reports the width of its widest line and no longer the box's. `TextPainter::size` still reports the box.
