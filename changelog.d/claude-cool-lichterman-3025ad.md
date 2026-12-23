### Changed

- Left-aligned text of a left-to-right paragraph, dragged with the window's edge, is broken into lines and painted again about when its lines move, and no longer at every width. Text placed by the box (centred, right-aligned, justified, right-to-left) is still broken once for each width to place its lines, and once more where they move. Text with a letter spaced back by more than its own width, or wider than its box, is broken at every width while one of its lines wraps. Text cut by an ellipsis is shaped again.
- `ShapedParagraph::size` of such left-aligned text is the box of its lines: laid out in a wider box, it reports the width of its widest line and no longer the box's. `TextPainter::size` still reports the box.
