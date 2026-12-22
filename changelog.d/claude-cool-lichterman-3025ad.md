### Changed

- Left-aligned text of a left-to-right paragraph keeps its lines and its `ShapedParagraph` while a drag of the window's edge moves none of them, where each new width broke it into lines and painted it again. Text placed by the box (centred, right-aligned, justified, right-to-left) is still broken once for each width, and text cut by an ellipsis shaped again.
- `ShapedParagraph::size` of such left-aligned text is the box of its lines: laid out in a wider box, it reports the width of its widest line and no longer the box's. `TextPainter::size` still reports the box.
